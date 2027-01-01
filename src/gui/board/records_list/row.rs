use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Pixels, SharedString, StyledImage,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        h_flex,
        tag::{Tag, TagVariant},
        v_flex,
    },
    div, img,
    prelude::{
        FluentBuilder, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
        Styled,
    },
    rems,
};
use rust_i18n::t;

use super::{
    super::{
        RopyBoard,
        color::{ClipboardColor, parse_clipboard_color},
        multi_selection::is_text,
        record_ops::HistoryMutation,
    },
    metrics::{
        GRID_COLOR_SWATCH_GAP, GRID_COLOR_SWATCH_HEIGHT, GRID_CONTENT_PREVIEW_LIMIT,
        GRID_CONTENT_PREVIEW_MAX_LINES, GRID_IMAGE_MAX_HEIGHT, LIST_CONTENT_PREVIEW_LIMIT,
        LIST_CONTENT_PREVIEW_MAX_LINES, TruncateOptions, file_detail_preview, file_display_name,
        truncate,
    },
};
use crate::{
    config::LayoutMode,
    gui::{SharedRecords, icons::ExtraIcon, settings::GlobalSettings},
    repository::{ClipboardRecord, ContentType, assets::thumb_path_for},
    utils::read_or_recover,
};

fn render_image_record(record: &ClipboardRecord, compact: bool) -> AnyElement {
    let path = PathBuf::from(&record.content);
    let max_height = rems(if compact { GRID_IMAGE_MAX_HEIGHT } else { 6.25 });
    img(thumb_path_for(&path))
        .max_h(max_height)
        .with_fallback(move || img(path.clone()).max_h(max_height).into_any_element())
        .into_any_element()
}

fn render_color_swatch(color: ClipboardColor, compact: bool, cx: &App) -> gpui_kit::Div {
    let swatch = div()
        .bg(color.to_gpui_rgba())
        .border_1()
        .border_color(cx.theme().border);

    if compact {
        swatch
            .w_full()
            .h(rems(GRID_COLOR_SWATCH_HEIGHT))
            .rounded_md()
    } else {
        swatch.size_4().rounded_sm()
    }
}

fn render_text_record(cx: &App, record: &ClipboardRecord, compact: bool) -> AnyElement {
    let trimmed_content = record.content.trim_start();

    let text = if compact {
        truncate(
            trimmed_content,
            GRID_CONTENT_PREVIEW_LIMIT,
            TruncateOptions::with_max_lines(GRID_CONTENT_PREVIEW_MAX_LINES),
        )
    } else {
        truncate(
            trimmed_content,
            LIST_CONTENT_PREVIEW_LIMIT,
            TruncateOptions::with_max_lines(LIST_CONTENT_PREVIEW_MAX_LINES),
        )
    };
    let text_element = div()
        .w_full()
        .min_w_0()
        .line_height(gpui_kit::relative(if compact { 1.25 } else { 1.5 }))
        .child(text);
    let text_element = if compact {
        text_element.text_xs()
    } else {
        text_element.text_sm()
    };

    if let Some(color) = parse_clipboard_color(&record.content) {
        if compact {
            v_flex()
                .w_full()
                .gap(rems(GRID_COLOR_SWATCH_GAP))
                .child(render_color_swatch(color, true, cx))
                .child(text_element)
                .into_any_element()
        } else {
            h_flex()
                .items_center()
                .gap_2()
                .child(render_color_swatch(color, false, cx))
                .child(text_element)
                .into_any_element()
        }
    } else {
        text_element.into_any_element()
    }
}

fn render_file_record(
    cx: &App,
    record: &ClipboardRecord,
    compact: bool,
    count: Option<usize>,
) -> AnyElement {
    let files = crate::repository::deserialize_file_paths(&record.content);
    if files.is_empty() {
        return div()
            .text_sm()
            .child(t!("record_file_empty"))
            .into_any_element();
    }

    let title = if files.len() == 1 {
        file_display_name(&files[0])
    } else {
        t!("record_file_count", count = count.unwrap_or(files.len())).into_owned()
    };
    let detail = file_detail_preview(&files, compact);

    v_flex()
        .gap_1()
        .child(div().text_sm().child(title))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .line_height(gpui_kit::relative(1.4))
                .child(truncate(
                    &detail,
                    if compact {
                        GRID_CONTENT_PREVIEW_LIMIT
                    } else {
                        LIST_CONTENT_PREVIEW_LIMIT
                    },
                    TruncateOptions::default(),
                )),
        )
        .into_any_element()
}

fn render_content_type_badge(cx: &App, icon: Icon) -> Tag {
    let accent = cx.theme().accent;
    Tag::new()
        .small()
        .with_variant(TagVariant::Custom {
            color: accent,
            foreground: cx.theme().accent_foreground,
            border: accent,
        })
        .child(icon.size_3())
}

fn render_rich_text_badge(cx: &App) -> Tag {
    render_content_type_badge(cx, Icon::new(IconName::FileText))
}

fn render_file_badge(cx: &App) -> Tag {
    render_content_type_badge(cx, Icon::new(ExtraIcon::FilterFiles))
}

struct RenderContext<'a> {
    state: &'a RecordsListState,
    index: usize,
    record: &'a ClipboardRecord,
    layout_mode: LayoutMode,
    batch_position: Option<usize>,
}

impl<'a> RenderContext<'a> {
    fn new(
        state: &'a RecordsListState,
        index: usize,
        record: &'a ClipboardRecord,
        layout_mode: LayoutMode,
    ) -> Self {
        let batch_position = state
            .batch
            .as_ref()
            .and_then(|ids| ids.iter().position(|&id| id == record.id))
            .map(|ix| ix + 1);
        Self {
            state,
            index,
            record,
            layout_mode,
            batch_position,
        }
    }

    const fn is_selected(&self) -> bool {
        if self.state.batch.is_some() {
            self.batch_position.is_some()
        } else {
            self.index == self.state.selected_index
        }
    }

    fn foreground(&self, cx: &App) -> gpui_kit::Hsla {
        if self.is_selected() {
            cx.theme().accent_foreground
        } else {
            cx.theme().secondary_foreground
        }
    }
}

struct RecordLabels {
    add_favorite: SharedString,
    remove_favorite: SharedString,
    pin: SharedString,
    unpin: SharedString,
    delete: SharedString,
    updating: SharedString,
}

pub(super) struct RecordsListState {
    supplied_indices: Arc<Vec<usize>>,
    window_start: Option<usize>,
    pub(super) records: SharedRecords,
    favorite_ids: Arc<HashSet<u64>>,
    file_counts: Arc<HashMap<u64, usize>>,
    selected_index: usize,
    batch: Option<Arc<Vec<u64>>>,
    labels: RecordLabels,
    hover_preview_enabled: bool,
    overlay_visible: bool,
    mutation_progress: Option<HistoryMutation>,
    view: gpui_kit::WeakEntity<RopyBoard>,
}

impl RecordsListState {
    pub(super) fn from_board(board: &RopyBoard, context: &Context<'_, RopyBoard>) -> Self {
        let overlay_visible = board.ui_state.any_overlay_visible();
        let (labels, hover_preview_setting) = GlobalSettings::read(context, |settings| {
            let locale = settings.language.code();
            (
                RecordLabels {
                    add_favorite: t!("record_add_favorite", locale = locale).into(),
                    remove_favorite: t!("record_remove_favorite", locale = locale).into(),
                    pin: t!("record_pin", locale = locale).into(),
                    unpin: t!("record_unpin", locale = locale).into(),
                    delete: t!("record_delete", locale = locale).into(),
                    updating: t!("history_operation_pending", locale = locale).into(),
                },
                settings.preview.hover_preview_enabled,
            )
        });
        Self {
            supplied_indices: board.supplied_indices.clone(),
            window_start: board.history.stored().then_some(board.history.cached.start),
            records: board.records.clone(),
            favorite_ids: board.favorite_ids.clone(),
            file_counts: board.history.file_counts.clone(),
            selected_index: board.selected_index,
            batch: board.batch.clone(),
            labels,
            hover_preview_enabled: hover_preview_setting
                && !overlay_visible
                && !board.is_hold_preview_active(),
            overlay_visible,
            mutation_progress: board.history_mutation.progress(),
            view: context.weak_entity(),
        }
    }

    pub(super) fn record_index(&self, index: usize) -> Option<usize> {
        self.window_start.map_or_else(
            || self.supplied_indices.get(index).copied(),
            |start| index.checked_sub(start),
        )
    }

    pub(super) fn render_list_row(&self, index: usize, cx: &App) -> AnyElement {
        let records = read_or_recover(&self.records);
        let Some(record) = self.record_index(index).and_then(|ix| records.get(ix)) else {
            // A jump outside the window must not collapse unmeasured rows or
            // attach a stale click target while the requested IDs are loading.
            return div().w_full().h(rems(3.5)).into_any_element();
        };
        let ctx = RenderContext::new(self, index, record, LayoutMode::List);
        let card = h_flex()
            .w_full()
            .p_3()
            .justify_between()
            .items_start()
            .gap_2()
            .when(self.batch.is_some(), |el| el.child(batch_marker(&ctx, cx)))
            .child(render_record_body(&ctx, cx))
            .when(self.batch.is_none(), |el| {
                el.child(render_record_actions(&ctx, cx))
            });
        let card = decorate_record_card(card, &ctx, cx);
        drop(records);
        div().pb_2().relative().child(card).into_any_element()
    }

    pub(super) fn render_grid_card(
        &self,
        index: usize,
        record: &ClipboardRecord,
        height: Pixels,
        cx: &App,
    ) -> AnyElement {
        let ctx = RenderContext::new(self, index, record, LayoutMode::Grid);
        let card = v_flex()
            .w_full()
            .h(height)
            .overflow_hidden()
            .px_1p5()
            .py_1()
            .gap_1()
            .child(render_grid_record_header(&ctx, cx))
            .child(render_record_body(&ctx, cx));
        decorate_record_card(card, &ctx, cx)
    }
}

fn render_record_body(ctx: &RenderContext<'_>, cx: &App) -> AnyElement {
    let compact = ctx.layout_mode == LayoutMode::Grid;
    let mut content = div()
        .flex_1()
        .min_w_0()
        .id(("record-content", ctx.record.id))
        .test_support();

    if ctx.state.hover_preview_enabled {
        let board = ctx.state.view.clone();
        let record_id = ctx.record.id;
        content = content.on_hover(move |hovered, window, cx| {
            let _ = board.update(cx, |board, cx| {
                board.on_record_hover(record_id, *hovered, window, cx);
            });
        });
    }

    if compact {
        content = content.overflow_hidden();
    }

    content = content.child(match ctx.record.content_type {
        ContentType::Text | ContentType::RichText => render_text_record(cx, ctx.record, compact),
        ContentType::Image => render_image_record(ctx.record, compact),
        ContentType::FilePath => render_file_record(
            cx,
            ctx.record,
            compact,
            ctx.state.file_counts.get(&ctx.record.id).copied(),
        ),
    });

    if !compact {
        content = content.child(render_record_meta(ctx, cx).mt_1());
    }

    content.into_any_element()
}

fn batch_marker(ctx: &RenderContext<'_>, cx: &App) -> impl IntoElement {
    let eligible = is_text(ctx.record);
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .min_w_5()
        .h_5()
        .justify_center()
        .rounded_full()
        .text_xs()
        .when(eligible, |el| {
            el.border_1().border_color(theme.muted_foreground)
        })
        .when(!eligible, |el| {
            el.child(Icon::new(IconName::CircleX).small())
        })
        .when_some(ctx.batch_position, |el, n| {
            el.bg(theme.primary)
                .border_color(theme.primary)
                .text_color(theme.primary_foreground)
                .px_1()
                .child(n.to_string())
        })
}

fn render_record_meta(ctx: &RenderContext<'_>, cx: &App) -> gpui_kit::Div {
    let record = ctx.record;
    let mut meta = h_flex().gap_1().when(ctx.state.batch.is_none(), |el| {
        el.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .bg(cx.theme().tokens.background)
                .px_1()
                .py_0()
                .rounded_sm()
                .child((ctx.index + 1).to_string()),
        )
    });

    if ctx.layout_mode == LayoutMode::List {
        meta = meta.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(record.created_at.format("%Y-%m-%d %H:%M:%S").to_string()),
        );
    }

    if record.content_type == ContentType::RichText {
        meta = meta.child(render_rich_text_badge(cx));
    } else if record.content_type == ContentType::FilePath {
        meta = meta.child(render_file_badge(cx));
    }

    meta
}

fn render_grid_record_header(ctx: &RenderContext<'_>, cx: &App) -> gpui_kit::Div {
    h_flex()
        .w_full()
        .justify_between()
        .items_start()
        .gap_1()
        .when(ctx.state.batch.is_some(), |el| {
            el.child(batch_marker(ctx, cx))
        })
        .child(div().flex_1().min_w_0().child(render_record_meta(ctx, cx)))
        .when(ctx.state.batch.is_none(), |el| {
            el.child(render_record_actions(ctx, cx))
        })
}

fn render_record_actions(ctx: &RenderContext<'_>, cx: &App) -> AnyElement {
    let compact = ctx.layout_mode == LayoutMode::Grid;
    let record_id = ctx.record.id;
    let labels = &ctx.state.labels;
    let button = |id: &'static str, icon: Icon, label: &SharedString| {
        Button::new((id, record_id))
            .xsmall()
            .icon(icon)
            .disabled(ctx.state.mutation_progress.is_some())
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
    };
    let show_progress = |button: Button| button.loading(true).tooltip(labels.updating.clone());
    let foreground = ctx.foreground(cx);
    let action_style = ButtonCustomVariant::new(cx)
        .foreground(foreground)
        .hover(foreground.opacity(0.10))
        .active(foreground.opacity(0.18));

    let favorite = ctx.state.favorite_ids.contains(&record_id);
    let view = ctx.state.view.clone();
    let favorite_button = button(
        "favorite-btn",
        Icon::new(if favorite {
            IconName::StarFill
        } else {
            IconName::Star
        }),
        if favorite {
            &labels.remove_favorite
        } else {
            &labels.add_favorite
        },
    )
    .custom(action_style)
    .when(favorite, ButtonVariants::primary)
    .toggled(favorite)
    .when(
        ctx.state.mutation_progress == Some(HistoryMutation::ToggleFavorite(record_id)),
        show_progress,
    )
    .on_click(move |_, _, cx| {
        let _ = view.update(cx, |this, cx| this.toggle_record_favorite(record_id, cx));
    });

    let pinned = ctx.record.pinned;
    let view = ctx.state.view.clone();
    let pin_button = button(
        "pin-btn",
        Icon::new(ExtraIcon::RecordPin),
        if pinned { &labels.unpin } else { &labels.pin },
    )
    .custom(action_style)
    .when(pinned, ButtonVariants::primary)
    .toggled(pinned)
    .when(
        ctx.state.mutation_progress == Some(HistoryMutation::TogglePin(record_id)),
        show_progress,
    )
    .on_click(move |_, _, cx| {
        let _ = view.update(cx, |this, cx| this.toggle_record_pin(record_id, cx));
    });

    let view = ctx.state.view.clone();
    let danger = cx.theme().danger;
    let delete_button = button(
        "delete-btn",
        Icon::new(ExtraIcon::RecordDelete),
        &labels.delete,
    )
    .custom(
        ButtonCustomVariant::new(cx)
            .foreground(danger)
            .hover(danger.opacity(0.12))
            .active(danger.opacity(0.20)),
    )
    .on_click(move |_, window, cx| {
        let _ = view.update(cx, |this, cx| {
            this.request_delete_record(record_id, window, cx)
        });
    });

    if compact {
        h_flex()
            .key_context("RopyCommand")
            .gap_0p5()
            .child(favorite_button)
            .child(pin_button)
            .child(delete_button)
            .into_any_element()
    } else {
        v_flex()
            .key_context("RopyCommand")
            .items_end()
            .gap_0p5()
            .child(h_flex().gap_0p5().child(favorite_button).child(pin_button))
            .child(delete_button)
            .into_any_element()
    }
}

fn decorate_record_card(card: gpui_kit::Div, ctx: &RenderContext<'_>, cx: &App) -> AnyElement {
    let view_click = ctx.state.view.clone();
    let view_move = ctx.state.view.clone();
    let record_id = ctx.record.id;
    let index = ctx.index;
    let overlay_visible = ctx.state.overlay_visible;

    let theme = cx.theme();
    let surface = if ctx.is_selected() {
        theme.tokens.accent
    } else {
        theme.tokens.secondary
    };
    let available = ctx.state.batch.is_none() || is_text(ctx.record);
    card.bg(surface)
        .text_color(ctx.foreground(cx))
        .rounded_md()
        .border_color(if ctx.index == ctx.state.selected_index {
            theme.foreground
        } else {
            theme.border
        })
        .border_1()
        .when(!available, |el| el.opacity(0.6))
        .when(!overlay_visible, |el| {
            el.when(available, Styled::cursor_pointer)
                .on_mouse_move(move |event, _, cx| {
                    if event.pressed_button.is_some() {
                        return;
                    }
                    let _ = view_move.update(cx, |board, cx| {
                        if board.selected_index != index
                            && !board.is_hold_preview_active()
                            && board.filtered_record_id_at(index) == Some(record_id)
                        {
                            board.history.cancel_advance();
                            board.selected_index = index;
                            cx.notify();
                        }
                    });
                })
        })
        .id(("record", ctx.record.id))
        .role(gpui_kit::Role::ListItem)
        .test_support()
        .aria_selected(ctx.is_selected())
        .when_some(ctx.batch_position, |el, position| {
            el.aria_description(t!("batch_position", position = position))
        })
        .when(!available, |el| el.aria_description(t!("batch_text_only")))
        .on_click(move |event, window, cx| {
            if overlay_visible {
                return;
            }
            // GPUI reports modifiers at mouse-up. Releasing Ctrl/Command first
            // must not turn a selection gesture into an immediate paste.
            let modifiers = event.modifiers();
            let batch_click = modifiers.secondary(cx)
                || matches!(event, ClickEvent::Mouse(mouse) if mouse.down.modifiers.secondary(cx));
            let _ = view_click.update(cx, |this, cx| {
                if this.filtered_record_id_at(index) != Some(record_id) {
                    return;
                }
                if this.batch.is_some() || batch_click {
                    this.toggle_batch_record(index, window, cx);
                } else if modifiers.shift {
                    this.confirm_record_as_plain_text(window, cx, index);
                } else {
                    this.confirm_record(window, cx, index);
                }
            });
        })
        .into_any_element()
}
