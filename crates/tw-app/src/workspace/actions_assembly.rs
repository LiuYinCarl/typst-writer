//! The workspace action registry: the root element every workspace-scoped
//! action handler is attached to. [`Render::render`](super) calls
//! [`WorkspaceView::assemble_actions`] and then layers the panes, the
//! overlay dialogs and the status bar on top, so this file is the single
//! index of the workspace's command wiring.

use super::*;

impl WorkspaceView {
    /// Build the workspace root with every `.on_action` handler
    /// registered. The handlers only close over the entity (`cx.listener`),
    /// so this needs no `window` and no mutable access to the workspace.
    pub(crate) fn assemble_actions(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme().clone();
        v_flex()
            // Key context for the workspace-scoped key bindings (find,
            // insert link): scoped entries rank below the editor's own
            // context, so its cmd-f / ctrl-k keep working while typing.
            .key_context("Workspace")
            // The root tracks a focus handle of its own, so it can take the
            // keyboard when the editor pane hides; the dispatch path through
            // this element is what carries every workspace action.
            .track_focus(&self.workspace_focus)
            .size_full()
            .text_color(theme.foreground)
            .on_action(cx.listener(Self::accept_completion))
            // New and open land in their own tab, so they cannot discard
            // the current document and need no confirmation.
            .on_action(cx.listener(|this, _: &New, window, cx| {
                if this.modal_open() {
                    return;
                }
                this.open_document_tab(String::new(), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Open, _, cx| {
                if this.modal_open() {
                    return;
                }
                this.handle_open(cx);
            }))
            .on_action(cx.listener(|this, action: &OpenRecent, window, cx| {
                if this.modal_open() {
                    return;
                }
                // The menu path reads the file off the UI thread; the
                // parameterized agent command keeps the blocking helper.
                this.open_path_in_background(action.path.clone(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                if this.modal_open() {
                    return;
                }
                // cmd-w closes the focused group's document; with the split
                // closed that is simply the active tab. Should the secondary
                // group be focused with its empty placeholder, the focused
                // document accessor falls back to the left group's tab, so
                // cmd-w still closes a real document instead of doing
                // nothing.
                let id = this.focus_doc().id;
                this.request_close_document(id, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSplit, window, cx| this.toggle_split(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SplitHorizontal, _, cx| this.set_split_direction(false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SplitVertical, _, cx| this.set_split_direction(true, cx)),
            )
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.guard_unsaved_changes(PendingFileAction::Quit, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearRecentFiles, _, cx| {
                this.settings.recent_files.clear();
                this.save_settings();
                this.refresh_app_menus(cx);
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &RevealInFinder, _, cx| this.reveal_current_document(cx)),
            )
            .on_action(cx.listener(|this, _: &PinPreviewEntry, _, cx| this.pin_preview_entry(cx)))
            .on_action(
                cx.listener(|this, _: &UnpinPreviewEntry, _, cx| this.unpin_preview_entry(cx)),
            )
            .on_action(cx.listener(|this, _: &Save, window, cx| this.handle_save(window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.handle_save_as(window, cx)))
            .on_action(cx.listener(|this, _: &ExportPdf, _, cx| this.handle_export_pdf(cx)))
            .on_action(cx.listener(|this, _: &TogglePreviewSide, _, cx| this.toggle_side(cx)))
            .on_action(cx.listener(|this, _: &ToggleEditorPane, window, cx| {
                this.toggle_editor_pane(window, cx)
            }))
            .on_action(cx.listener(|this, _: &TogglePreviewPane, window, cx| {
                this.toggle_preview_pane(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSymbols, window, cx| this.toggle_symbols(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleTree, window, cx| this.toggle_tree(window, cx)))
            .on_action(cx.listener(|this, _: &PinTreeRoot, window, cx| {
                this.handle_pin_tree_root(window, cx)
            }))
            .on_action(cx.listener(|this, _: &UnpinTreeRoot, _, cx| this.unpin_tree_root(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleDiagnostics, _, cx| this.toggle_diagnostics(cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshPreview, _, cx| {
                if this.modal_open() {
                    return;
                }
                this.submit_entry(cx);
                // The status surfaces report the entry; flip whichever slot
                // currently carries it.
                match this.pinned_doc_index() {
                    Some(ix) => this.documents[ix].compile_status = CompileStatus::Compiling,
                    None if this.pinned_entry.is_some() => this.clear_pinned_slots(),
                    None => this.focus_doc_mut().compile_status = CompileStatus::Compiling,
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| {
                this.zoom_focused(Some(settings::ZOOM_STEP), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| {
                this.zoom_focused(Some(-settings::ZOOM_STEP), window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ZoomReset, window, cx| this.zoom_focused(None, window, cx)),
            )
            // Appearance: real implementations backed by settings persistence.
            .on_action(cx.listener(|this, _: &SetThemeSystem, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::System, cx)
            }))
            .on_action(cx.listener(|this, _: &SetThemeLight, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::Light, cx)
            }))
            .on_action(cx.listener(|this, _: &SetThemeDark, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::Dark, cx)
            }))
            .on_action(cx.listener(|_, _: &OpenTypstDocs, _, _| open_typst_docs()))
            .on_action(cx.listener(|_, _: &About, window, cx| {
                window.push_notification(
                    gpui_component::notification::Notification::info(format!(
                        "typst-writer {}",
                        env!("CARGO_PKG_VERSION")
                    )),
                    cx,
                );
            }))
            // Real: view switches, auto-save and export actions, all
            // backed by settings or the export module.
            .on_action(
                cx.listener(|this, _: &ToggleLivePreview, _, cx| this.toggle_live_preview(cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleScrollSync, _, cx| this.toggle_scroll_sync(cx)))
            .on_action(cx.listener(|this, _: &ToggleLineNumbers, window, cx| {
                this.toggle_line_numbers(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSoftWrap, window, cx| {
                    this.toggle_soft_wrap(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleAutoSave, _, cx| this.toggle_auto_save(cx)))
            .on_action(
                cx.listener(|this, _: &ExportPng, window, cx| this.handle_export_png(window, cx)),
            )
            // Find and replace open the editor's built-in search overlay
            // (replace adds the replacement row). While the editor holds
            // focus its own cmd-f binding opens the same overlay first, so
            // these handlers answer the menu items and the keys pressed
            // outside the editor.
            .on_action(cx.listener(|this, _: &Find, _, cx| this.open_editor_search(false, cx)))
            .on_action(cx.listener(|this, _: &Replace, _, cx| this.open_editor_search(true, cx)))
            // Insert menu: snippets go through the same one-step undoable
            // EditPlan channel as the format commands; the table and link
            // commands open their dialogs first.
            .on_action(cx.listener(|this, _: &InlineMath, window, cx| {
                this.apply_format(
                    |t, r| tw_markup::insert::insert_snippet(t, r, tw_markup::insert::INLINE_MATH),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &BlockMath, window, cx| {
                this.apply_format(
                    |t, r| tw_markup::insert::insert_snippet(t, r, tw_markup::insert::BLOCK_MATH),
                    window,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &InsertTable, window, cx| this.open_table_dialog(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &InsertImage, window, cx| this.insert_image(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &InsertLink, window, cx| this.open_link_dialog(window, cx)),
            )
            .on_action(cx.listener(|this, _: &InsertOutline, window, cx| {
                this.apply_format(
                    |t, r| tw_markup::insert::insert_snippet(t, r, tw_markup::insert::OUTLINE),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &InsertHorizontalRule, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::insert::insert_snippet(t, r, tw_markup::insert::HORIZONTAL_RULE)
                    },
                    window,
                    cx,
                )
            }))
            // Navigation: the goto dialog, the outline sidebar and the
            // cursor history commands.
            .on_action(
                cx.listener(|this, _: &GotoLine, window, cx| this.open_goto_dialog(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GotoOutline, window, cx| this.toggle_outline(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CursorBack, window, cx| this.handle_cursor_back(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CursorForward, window, cx| {
                this.handle_cursor_forward(window, cx)
            }))
            // Wired to the format primitives module and overlay pickers.
            .on_action(cx.listener(|this, _: &NewFromTemplate, window, cx| {
                if this.modal_open() {
                    return;
                }
                this.open_template_picker(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &FontFamily, window, cx| this.open_font_picker(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &TextColor, window, cx| this.open_color_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleBold, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Bold,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleItalic, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Italic,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleUnderline, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Underline,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleStrike, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Strike,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleHighlight, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Highlight,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ClearFormatting, window, cx| {
                this.apply_format(tw_markup::format::clear_formatting_plan, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Blockquote, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::Quote,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignCenter, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::AlignCenter,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignLeft, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::AlignLeft,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignRight, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::wrap_selection_plan(
                            t,
                            r,
                            tw_markup::format::CharStyle::AlignRight,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading1, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::Heading(1),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading2, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::Heading(2),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading3, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::Heading(3),
                        )
                    },
                    window,
                    cx,
                )
            }))
            // Shift the covered heading levels by one; plain lines only gain
            // a heading when demoting (positive shift), and promote never
            // cancels a heading (see `LineOp::HeadingShift`).
            .on_action(cx.listener(|this, _: &HeadingPromote, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::HeadingShift(-1),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &HeadingDemote, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::HeadingShift(1),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &CodeBlock, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::CodeFence,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &BulletList, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::BulletList,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &OrderedList, window, cx| {
                this.apply_format(
                    |t, r| {
                        tw_markup::format::transform_lines_plan(
                            t,
                            r,
                            tw_markup::format::LineOp::OrderedList,
                        )
                    },
                    window,
                    cx,
                )
            }))
    }
}
