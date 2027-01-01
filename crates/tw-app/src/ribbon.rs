//! The persistent format toolbar (the ribbon): one always-visible row of
//! buttons for the commands a rich-text editor keeps at hand -- headings,
//! character styles, paragraph structure, alignment, math entry with quick
//! symbols, and the insert commands. Every button dispatches the very
//! action the menus and keybindings bind, so a click reaches the focused
//! document through the regular action pipeline (`actions_assembly.rs`);
//! the title bar's math button pioneered this dispatch pattern.
//!
//! The buttons carry no active state on purpose for now: reporting whether
//! the caret sits in a heading or inside bold markers would mean deriving
//! the formatting from the buffer on every frame, and the underlying
//! transforms are lexical best-effort passes, so the first version only
//! dispatches.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, SharedString, Styled as _,
    WeakEntity, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme, Sizable as _, h_flex};

use crate::assets::Lucide;
use crate::workspace::WorkspaceView;
use crate::{
    AlignCenter, AlignLeft, AlignRight, BlockMath, Blockquote, BulletList, ClearFormatting,
    CodeBlock, FontFamily, Heading1, Heading2, InlineMath, InsertImage, InsertLink, InsertOutline,
    InsertTable, OrderedList, TextColor, ToggleBold, ToggleItalic, ToggleStrike, ToggleUnderline,
};

/// Quick-insert symbols of the formula group as `(name, codex path,
/// character)` triples. The name doubles as the button-id suffix, the
/// character as the button label. The set is exactly the entries resolvable
/// in the codex catalog, so the buttons reuse the symbol panel's insert path
/// unchanged; the catalog has no radical-sign entry, which is why none is
/// offered here -- structured math goes through the block-math button.
const QUICK_SYMBOLS: [(&str, &str, char); 6] = [
    ("sum", "sum", '∑'),
    ("integral", "integral", '∫'),
    ("alpha", "alpha", 'α'),
    ("beta", "beta", 'β'),
    ("pi", "pi", 'π'),
    ("arrow", "arrow.r", '→'),
];

impl WorkspaceView {
    /// The format toolbar of the focused editor group, rendered between the
    /// group's tab strip and its editor.
    pub(crate) fn render_format_toolbar(&self, cx: &Context<Self>) -> Div {
        self.format_toolbar("ribbon", cx)
    }

    /// The format toolbar for the secondary split group. Its buttons live in
    /// their own element-id namespace, because the two groups are mounted in
    /// the same window and GPUI panics on duplicate element ids.
    pub(crate) fn render_secondary_format_toolbar(&self, cx: &Context<Self>) -> Div {
        self.format_toolbar("ribbon-sec", cx)
    }

    fn format_toolbar(&self, prefix: &'static str, cx: &Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let workspace = cx.entity().downgrade();
        let act = |name: &'static str,
                   icon: Lucide,
                   tooltip: &'static str,
                   action: &'static dyn gpui::Action|
         -> Button {
            action_button(format!("{prefix}-{name}"), icon, tooltip, action)
        };
        let sym = |name: &'static str, label: char, path: &'static str| -> Button {
            symbol_button(&workspace, format!("{prefix}-sym-{name}"), label, path)
        };
        // Hairline between button groups, matching the title bar's.
        let separator = || {
            div()
                .flex_none()
                .mx_1()
                .w(px(1.0))
                .h(px(16.0))
                .bg(theme.border)
        };

        // The row wraps instead of overflowing: on a narrow window (or with
        // the tree and preview both open) the second row keeps every button
        // reachable, the way a floating palette behaves.
        h_flex()
            .debug_selector(move || prefix.to_string())
            .flex_none()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_0p5()
            .px_1()
            .py_0p5()
            .bg(theme.tokens.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            // Headings.
            .child(act("heading-1", Lucide::Heading1, "标题 1", &Heading1))
            .child(act("heading-2", Lucide::Heading2, "标题 2", &Heading2))
            .child(separator())
            // Font family picker and character styles.
            .child(
                Button::new(format!("{prefix}-font"))
                    .ghost()
                    .small()
                    .debug_selector(move || format!("{prefix}-font"))
                    .icon(Lucide::CaseSensitive)
                    .label("字体")
                    .tooltip("选择字体…")
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(FontFamily), cx);
                    }),
            )
            .child(act("bold", Lucide::Bold, "粗体", &ToggleBold))
            .child(act("italic", Lucide::Italic, "斜体", &ToggleItalic))
            .child(act(
                "underline",
                Lucide::Underline,
                "下划线",
                &ToggleUnderline,
            ))
            .child(act(
                "strike",
                Lucide::Strikethrough,
                "删除线",
                &ToggleStrike,
            ))
            .child(act(
                "clear-format",
                Lucide::Eraser,
                "清除格式",
                &ClearFormatting,
            ))
            .child(separator())
            // Paragraph structure.
            .child(act("bullet-list", Lucide::List, "无序列表", &BulletList))
            .child(act(
                "ordered-list",
                Lucide::ListOrdered,
                "有序列表",
                &OrderedList,
            ))
            .child(act("blockquote", Lucide::TextQuote, "引用块", &Blockquote))
            .child(act("code-fence", Lucide::CodeXml, "代码块", &CodeBlock))
            .child(separator())
            // Alignment.
            .child(act("align-left", Lucide::AlignLeft, "左对齐", &AlignLeft))
            .child(act(
                "align-center",
                Lucide::AlignCenter,
                "居中",
                &AlignCenter,
            ))
            .child(act(
                "align-right",
                Lucide::AlignRight,
                "右对齐",
                &AlignRight,
            ))
            .child(separator())
            // Math and quick symbols.
            .child(act(
                "inline-math",
                Lucide::FunctionSquare,
                "行内公式",
                &InlineMath,
            ))
            .child(act(
                "block-math",
                Lucide::SquareRadical,
                "独立公式",
                &BlockMath,
            ))
            .children(
                QUICK_SYMBOLS
                    .iter()
                    .map(|(name, path, label)| sym(name, *label, path)),
            )
            .child(separator())
            // Insert commands.
            .child(act("outline", Lucide::BookOpen, "大纲", &InsertOutline))
            .child(act("link", Lucide::Link, "链接…", &InsertLink))
            .child(act("image", Lucide::Image, "图片…", &InsertImage))
            .child(act("table", Lucide::Table, "表格…", &InsertTable))
            .child(act("text-color", Lucide::Palette, "文字颜色…", &TextColor))
    }
}

/// An icon-only ribbon button that dispatches `action` on click. The tooltip
/// doubles as the accessible name and shows the command's menu shortcut. A
/// press never moves keyboard focus: gpui-component buttons swallow the
/// default mouse-down handling, so the editor keeps its caret and selection.
fn action_button(
    id: String,
    icon: Lucide,
    tooltip: &'static str,
    action: &'static dyn gpui::Action,
) -> Button {
    Button::new(id.clone())
        .ghost()
        .small()
        .debug_selector(move || id.clone())
        .icon(icon)
        .tooltip_with_action(tooltip, action, None)
        .on_click(move |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        })
}

/// A text button inserting one quick symbol through the symbol panel's own
/// insert path (catalog entry, usage recording, editor refocus).
fn symbol_button(
    workspace: &WeakEntity<WorkspaceView>,
    id: String,
    label: char,
    path: &'static str,
) -> Button {
    let workspace = workspace.clone();
    let tooltip: SharedString = format!("插入 {label}").into();
    Button::new(id.clone())
        .ghost()
        .small()
        .debug_selector(move || id.clone())
        .label(label.to_string())
        .tooltip(tooltip)
        .on_click(move |_, window, cx| {
            if let Some(workspace) = workspace.upgrade() {
                workspace.update(cx, |this, cx| {
                    if let Some(entry) = this.catalog.get(path).cloned() {
                        this.insert_symbol(&entry, window, cx);
                    }
                });
            }
        })
}
