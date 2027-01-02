//! Shared Typst lexical and line facts for the markup transforms.
//!
//! Typst's own `typst-syntax` parser is the authority for the facts that need
//! real lexer rules: which delimiters are emphasis tokens (word boundaries and
//! escapes included), how emphasis pairs nest, where raw spans begin and end
//! (backtick runs of matching length, inline or blocky), and which brackets
//! and parentheses are real syntax tokens. The transforms in this crate never
//! reimplement those rules; they parse once through [`TypstFacts`] and share
//! the line-marker and EOL helpers below as well.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use typst_syntax::{SyntaxKind, SyntaxNode, parse};

/// One raw segment found by the Typst lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawSpan {
    /// Byte range of the raw segment, delimiters included.
    pub(crate) range: Range<usize>,
    /// Length of the opening backtick run (1 for inline raw, 2 for the empty
    /// `` form, 3 or more for blocky raw).
    pub(crate) backticks: usize,
}

/// Lexical facts collected from one Typst syntax tree.
#[derive(Debug, Default)]
pub(crate) struct TypstFacts {
    raw: Vec<RawSpan>,
    hashes: HashSet<usize>,
    /// Both directions of every matched syntax bracket/paren pair.
    pairs: HashMap<usize, usize>,
    /// Content ranges of well-formed `*...*` strong nodes.
    strong: Vec<Range<usize>>,
    /// Content ranges of well-formed `_..._` emph nodes.
    emph: Vec<Range<usize>>,
}

impl TypstFacts {
    /// Parse `text` and collect the facts the transforms need.
    pub(crate) fn parse(text: &str) -> Self {
        let root = parse(text);
        let mut facts = Self::default();
        let mut brackets = Vec::new();
        let mut parens = Vec::new();
        facts.walk(&root, 0, text, &mut brackets, &mut parens);
        facts
    }

    fn walk(
        &mut self,
        node: &SyntaxNode,
        offset: usize,
        text: &str,
        brackets: &mut Vec<usize>,
        parens: &mut Vec<usize>,
    ) {
        let kind = node.kind();
        let len = node.len();
        let end = offset + len;
        if kind == SyntaxKind::Raw {
            self.raw.push(RawSpan {
                range: offset..end,
                backticks: opening_backticks(text, offset),
            });
        } else if kind == SyntaxKind::Error && len > 0 && node.leaf_text().starts_with('`') {
            // An unclosed raw segment is lexed as an error stretching to the
            // end of its block (or document); it is raw content all the same.
            self.raw.push(RawSpan {
                range: offset..end,
                backticks: opening_backticks(text, offset),
            });
        } else if kind == SyntaxKind::Strong || kind == SyntaxKind::Emph {
            let expected = if kind == SyntaxKind::Strong {
                SyntaxKind::Star
            } else {
                SyntaxKind::Underscore
            };
            let mut children = node.children();
            let first = children.next();
            let last = node.children().last();
            let valid = first.is_some_and(|child| child.kind() == expected)
                && last.is_some_and(|child| child.kind() == expected)
                && len >= 2;
            if valid {
                let content = (offset + 1)..(end - 1);
                if kind == SyntaxKind::Strong {
                    self.strong.push(content);
                } else {
                    self.emph.push(content);
                }
            }
        }

        if node.children().len() == 0 {
            match kind {
                SyntaxKind::Hash => {
                    self.hashes.insert(offset);
                }
                SyntaxKind::LeftBracket => brackets.push(offset),
                SyntaxKind::RightBracket => {
                    if let Some(open) = brackets.pop() {
                        self.pairs.insert(open, offset);
                        self.pairs.insert(offset, open);
                    }
                }
                SyntaxKind::LeftParen => parens.push(offset),
                SyntaxKind::RightParen => {
                    if let Some(open) = parens.pop() {
                        self.pairs.insert(open, offset);
                        self.pairs.insert(offset, open);
                    }
                }
                _ => {}
            }
            return;
        }

        let mut cursor = offset;
        for child in node.children() {
            self.walk(child, cursor, text, brackets, parens);
            cursor += child.len();
        }
    }

    /// All raw segments, in document order.
    pub(crate) fn raw_spans(&self) -> &[RawSpan] {
        &self.raw
    }

    /// Whether `offset` is a real `#` token (not escaped, quoted, commented or
    /// inside raw content).
    pub(crate) fn is_hash(&self, offset: usize) -> bool {
        self.hashes.contains(&offset)
    }

    /// The matching bracket or parenthesis for a real syntax token.
    pub(crate) fn pair(&self, offset: usize) -> Option<usize> {
        self.pairs.get(&offset).copied()
    }

    /// Whether `range` is exactly the content of a well-formed delimiter
    /// wrap: `*...*` for `*`, `_..._` for `_`.
    pub(crate) fn is_delimiter_content(&self, range: &Range<usize>, delim: u8) -> bool {
        let mut content = match delim {
            b'*' => self.strong.iter(),
            b'_' => self.emph.iter(),
            _ => return false,
        };
        content.any(|candidate| candidate == range)
    }

    /// The content range of the nearest enclosing well-formed delimiter wrap
    /// of `delim` that contains `range`, or `None`. Ties keep the first node
    /// in document order; the caller compares span lengths across styles.
    pub(crate) fn enclosing_delimiter(
        &self,
        range: &Range<usize>,
        delim: u8,
    ) -> Option<Range<usize>> {
        let candidates = match delim {
            b'*' => &self.strong,
            b'_' => &self.emph,
            _ => return None,
        };
        candidates
            .iter()
            .filter(|content| content.start <= range.start && range.end <= content.end)
            .min_by_key(|content| content.end - content.start)
            .cloned()
    }

    /// Whether `range` lies inside a raw segment. An empty range is inside
    /// raw when its position lies between the delimiters; a non-empty range
    /// must be fully contained in one segment.
    pub(crate) fn range_in_raw(&self, range: &Range<usize>) -> bool {
        if range.start == range.end {
            return self
                .raw
                .iter()
                .any(|raw| raw.range.start <= range.start && range.start < raw.range.end);
        }
        self.raw
            .iter()
            .any(|raw| raw.range.start <= range.start && range.end <= raw.range.end)
    }

    /// Whether a line starting at `offset` starts inside raw content.
    ///
    /// Used by the outline and document-font scan: a heading marker or
    /// `#set` rule must start at column zero, so only a raw segment covering
    /// that byte hides it. Inline raw later in a heading title does not.
    pub(crate) fn line_start_in_raw(&self, offset: usize) -> bool {
        self.raw
            .iter()
            .any(|raw| raw.range.start <= offset && offset < raw.range.end)
    }
}

/// Count the backticks opening the raw segment at `offset`.
fn opening_backticks(text: &str, offset: usize) -> usize {
    text.as_bytes()[offset..]
        .iter()
        .take_while(|&&byte| byte == b'`')
        .count()
        .max(1)
}

/// Leading line marker recognized at column zero by the Typst lexer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineMarker {
    /// A run of `=` followed by Typst's `space_or_end`.
    Heading { level: usize, space: bool },
    /// `-` followed by Typst's `space_or_end`.
    Bullet,
    /// `+` followed by Typst's `space_or_end`.
    Ordered,
}

/// Typst's lexer `space_or_end`: whitespace (Unicode-aware), the end of the
/// line content, or the start of a line/block comment.
fn space_or_end(rest: &str) -> bool {
    rest.is_empty()
        || rest.chars().next().is_some_and(char::is_whitespace)
        || rest.starts_with("//")
        || rest.starts_with("/*")
}

/// Remove the one separator character a marker consumes when the separator is
/// whitespace. A comment separator consumes nothing, so the comment stays in
/// the remainder (and the outline can recognize an empty title).
fn after_separator(rest: &str) -> &str {
    match rest.chars().next() {
        Some(ch) if ch.is_whitespace() => &rest[ch.len_utf8()..],
        _ => rest,
    }
}

/// Split one line (without its terminator) into its leading Typst marker and
/// the remainder after the marker and its optional single whitespace
/// separator.
pub(crate) fn split_line_marker(line: &str) -> (Option<LineMarker>, &str) {
    let bytes = line.as_bytes();
    let level = bytes.iter().take_while(|&&byte| byte == b'=').count();
    if level > 0 {
        let rest = &line[level..];
        if space_or_end(rest) {
            let space = rest.chars().next().is_some_and(char::is_whitespace);
            return (
                Some(LineMarker::Heading { level, space }),
                after_separator(rest),
            );
        }
    }
    if bytes.first() == Some(&b'-') {
        let rest = &line[1..];
        if space_or_end(rest) {
            return (Some(LineMarker::Bullet), after_separator(rest));
        }
    }
    if bytes.first() == Some(&b'+') {
        let rest = &line[1..];
        if space_or_end(rest) {
            return (Some(LineMarker::Ordered), after_separator(rest));
        }
    }
    (None, line)
}

/// The heading title of a line, with the marker removed and leading markup
/// comments that Typst would ignore skipped. Returns the level and title.
pub(crate) fn heading_of_line(line: &str) -> Option<(usize, String)> {
    let (marker, rest) = split_line_marker(line);
    let LineMarker::Heading { level, .. } = marker? else {
        return None;
    };
    Some((level, strip_leading_comments(rest).trim().to_string()))
}

/// Skip leading markup comments and whitespace, returning the remaining
/// title text. A line comment (`//`) consumes the rest of the line, so the
/// title becomes empty; block comments nest and may be followed by a title.
fn strip_leading_comments(mut rest: &str) -> &str {
    loop {
        rest = rest.trim_start();
        if rest.starts_with("//") {
            return "";
        }
        if rest.starts_with("/*") {
            let Some(end) = block_comment_end(rest) else {
                return "";
            };
            rest = &rest[end..];
            continue;
        }
        return rest;
    }
}

/// Byte offset just past the nested block comment starting at `text[0]`.
fn block_comment_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index + 1 < bytes.len() {
        match (bytes[index], bytes[index + 1]) {
            (b'/', b'*') => {
                depth += 1;
                index += 2;
            }
            (b'*', b'/') => {
                depth = depth.checked_sub(1)?;
                index += 2;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => index += 1,
        }
    }
    None
}

/// Normalize one terminator to its spelling, or `None` for the empty EOL of
/// the final line.
fn normalized_eol(eol: &str) -> Option<&'static str> {
    match eol {
        "\r\n" => Some("\r\n"),
        "\r" => Some("\r"),
        "\n" => Some("\n"),
        _ => None,
    }
}

/// The document's preferred EOL spelling: the first terminator found, with
/// `\n` for a document that has none. Used when inserting a new line rule.
pub(crate) fn preferred_eol(text: &str) -> &'static str {
    tw_text::lines(text)
        .find_map(|line| normalized_eol(line.eol))
        .unwrap_or("\n")
}

/// The EOL spelling to use around the covered line group `first..=last`:
/// the group's own terminator when it has one, otherwise the nearest
/// surrounding terminator (previous line first, then later lines), falling
/// back to `\n` in a document with no line breaks.
pub(crate) fn eol_around_lines(
    lines: &[tw_text::Line<'_>],
    first: usize,
    last: usize,
) -> &'static str {
    lines[first..=last]
        .iter()
        .find_map(|line| normalized_eol(line.eol))
        .or_else(|| {
            lines[..first]
                .iter()
                .rev()
                .find_map(|line| normalized_eol(line.eol))
        })
        .or_else(|| {
            lines[last + 1..]
                .iter()
                .find_map(|line| normalized_eol(line.eol))
        })
        .unwrap_or("\n")
}
