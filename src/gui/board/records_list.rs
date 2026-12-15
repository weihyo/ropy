mod masonry;
mod metrics;
mod row;

use gpui_kit::{
    AnyElement, Bounds, Context, Div, ListOffset, ListState, Pixels, Point, Size, Window,
    base::TestSupportExt,
    component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    div, list, point,
    prelude::{InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled},
    px, size,
};
pub(super) use masonry::MasonryState;
use masonry::{GridMasonry, grid_available_width};
pub(super) use metrics::{
    estimated_grid_card_height, list_row_for_selected_index, visible_list_len,
};
use row::RecordsListState;

use super::RopyBoard;
use crate::config::LayoutMode;

fn render_records_scrollbar(scrollbar: Scrollbar) -> Div {
    // The board's trailing padding is the scrollbar gutter. Use this overlay's
    // bounds rather than the handle's bounds, which end at the card edge.
    div()
        .absolute()
        .top_0()
        .left_0()
        .right(gpui_kit::rems(-1.0))
        .bottom_0()
        .child(scrollbar.viewport_from_layout())
}

/// GPUI gives unmeasured rows zero height, including every row added by
/// `splice`. Use a logical row scale for the thumb so a drag can reach
/// the tail without measuring offscreen rows or rebuilding earlier pages.
#[derive(Clone)]
struct ListScrollbar {
    list: ListState,
    row_height: Pixels,
}

impl ScrollbarHandle for ListScrollbar {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "logical positions only need pixel precision"
    )]
    fn content_size(&self) -> Size<Pixels> {
        if self.list.is_scrolled_to_end().is_some() {
            return self.list.content_size();
        }
        let viewport = self.viewport_bounds();
        let height = self.row_height * self.list.item_count() as f32;
        size(viewport.size.width, height)
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "logical positions only need pixel precision"
    )]
    fn offset(&self) -> Point<Pixels> {
        if self.list.is_scrolled_to_end().is_some() {
            return self.list.offset();
        }
        let top = self.list.logical_scroll_top();
        let height = self
            .list
            .bounds_for_item(top.item_ix)
            .map_or(self.row_height, |b| b.size.height);
        let fraction = top.offset_in_item / height.max(px(1.));
        point(px(0.), -self.row_height * (top.item_ix as f32 + fraction))
    }

    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "nonnegative row position is clamped by ListState"
    )]
    fn set_offset(&self, offset: Point<Pixels>) {
        if self.list.is_scrolled_to_end().is_some() {
            self.list.set_offset(offset);
            return;
        }
        let y = (-offset.y).max(px(0.));
        if y > px(0.)
            && y + self.viewport_bounds().size.height + px(1.) >= self.content_size().height
        {
            self.list.scroll_to_end();
        } else {
            let row = y / self.row_height;
            let item_ix = row as usize;
            let height = self
                .list
                .bounds_for_item(item_ix)
                .map_or(self.row_height, |b| b.size.height);
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: height * row.fract(),
            });
        }
    }
}

impl RopyBoard {
    pub(super) fn grid_item_layout(&self) -> std::sync::Arc<masonry::MasonryLayout> {
        self.grid_layout
            .layout(&self.supplied_indices, &self.records, &self.history.rows)
    }

    pub(super) fn visible_list_rows(&self, first: usize) -> usize {
        let bottom = self.list_state.viewport_bounds().bottom();
        (first..self.filtered_record_len())
            .take_while(|&ix| {
                self.list_state
                    .bounds_for_item(ix)
                    .is_some_and(|b| b.top() < bottom)
            })
            .count()
    }

    /// Called after layout, including wheel, scrollbar, reveal and resize frames.
    pub(super) fn check_history_viewport(&mut self, cx: &mut Context<'_, Self>) {
        let count = self.filtered_record_len();
        if count == 0 {
            return;
        }
        if self.history.reveal_after_layout && self.grid_scroll_handle.bounds().size.height > px(0.)
        {
            self.history.reveal_after_layout = false;
            self.reveal_selected_record();
            cx.notify();
            return;
        }
        let (first, near, end) = match self.layout_mode {
            LayoutMode::List => {
                let viewport = self.list_state.viewport_bounds();
                if viewport.size.height <= px(0.) {
                    return;
                }
                let first = self.list_state.logical_scroll_top().item_ix;
                let visible = self.visible_list_rows(first);
                if visible == 0 {
                    return;
                }
                let remaining = count.saturating_sub(first + visible);
                (first, remaining <= visible, remaining == 0)
            }
            LayoutMode::Grid => {
                let height = self.grid_scroll_handle.bounds().size.height;
                if height <= px(0.) {
                    return;
                }
                let layout = self.grid_item_layout();
                let remaining =
                    px(layout.total_height) + self.grid_scroll_handle.offset().y - height;
                (
                    layout.first_visible(-self.grid_scroll_handle.offset().y),
                    remaining <= height,
                    remaining <= px(1.),
                )
            }
        };
        self.prefetch_history(first, near, end, cx);
    }

    pub(crate) fn render_records_list(
        &self,
        window: &Window,
        context: &Context<'_, Self>,
    ) -> AnyElement {
        if self.layout_mode == LayoutMode::Grid {
            self.grid_layout
                .set_geometry(grid_available_width(window), window.rem_size());
            return GridMasonry::new(
                RecordsListState::from_board(self, context),
                self.grid_scroll_handle.clone(),
                self.grid_item_layout(),
            )
            .into_any_element();
        }

        let list_state = self.list_state.clone();
        let scrollbar_state = ListScrollbar {
            list: list_state.clone(),
            row_height: window.rem_size() * 3.5,
        };
        let state = RecordsListState::from_board(self, context);

        div()
            .id("records-list")
            .role(gpui_kit::Role::List)
            .test_support()
            .relative()
            .w_full()
            .flex_1()
            .child(
                list(list_state, move |index, _, cx| {
                    state.render_list_row(index, cx)
                })
                .size_full(),
            )
            .child(render_records_scrollbar(
                Scrollbar::vertical(&scrollbar_state).mode(ScrollbarMode::Scrolling),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        App, AppContext, Render, ScrollHandle, TestAppContext, Window, WindowOptions,
        component::scroll::{Scrollbar, ScrollbarMode},
        div, point,
        prelude::{
            InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
        },
        px,
        test::{TestSupportExt, TestWindowExt},
    };

    struct ScrollbarFixture {
        handle: ScrollHandle,
    }

    impl Render for ScrollbarFixture {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui_kit::Context<'_, Self>,
        ) -> impl IntoElement {
            div().id("board").test_support().size_full().p_4().child(
                div()
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("content")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.handle)
                            .child(div().h(px(4000.))),
                    )
                    .child(super::render_records_scrollbar(
                        Scrollbar::vertical(&self.handle).mode(ScrollbarMode::Always),
                    )),
            )
        }
    }

    #[gpui_kit::test]
    #[expect(clippy::expect_used, reason = "headless fixture setup must succeed")]
    fn test_records_scrollbar_gutter_click_scrolls_history(cx: &mut TestAppContext) {
        let scroll_handle = ScrollHandle::default();
        let handle = scroll_handle.clone();
        let window = crate::gui::app::wait_for_test_window(cx, |cx: &mut App| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| ScrollbarFixture { handle })
            })
        })
        .expect("open scrollbar fixture")
        .0;
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let bounds = window.find("board").bounds();
            window.click_at(
                "board",
                point(bounds.size.width - px(8.), bounds.size.height / 2.),
                cx,
            );
            assert!(
                scroll_handle.offset().y < px(0.),
                "clicking the trailing gutter must scroll the history"
            );
        })
        .expect("test scrollbar gutter");
    }
}
