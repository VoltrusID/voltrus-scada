//! Warming the pages after sign-in: each page the user may open is drawn
//! once, out of sight, one page per frame. It is rendered, laid out,
//! prepainted and painted like a shown page, at the page's size and place
//! but fully transparent and under a layer that takes the mouse: its view
//! is made and kept, its fonts loaded, its text shaped and its glyphs and
//! icons rasterized into the atlas (GPUI skips glyphs outside the clip, so
//! a clipped page would leave that work to its first show). The first
//! switch to it then costs what any later one does. The meter keeps these
//! frames out of its figures and reports each page's warm-up apart.

use gpui::prelude::*;
use gpui::{AnyElement, AnyView, Context, Entity, Pixels, Size, Window, div};
use vt_ui::theme::TITLE_BAR_HEIGHT;

use super::views::cached::CachedView;
use super::{Console, Phase, pages};

/// A page view drawn in full where pages go, `size` large, transparent,
/// with a layer over it that takes every mouse event: nothing of it is
/// seen, hovered or clicked. Put it before the shown page.
pub(crate) fn hidden(view: Entity<CachedView>, size: Size<Pixels>) -> AnyElement {
    // Its own element id: without it the hidden view's cached frame is
    // keyed as the page slot's (the same view at the same place and size),
    // and the slot could replay the transparent warm-up frame, a blank page.
    div()
        .id("warm")
        .absolute()
        .top(TITLE_BAR_HEIGHT)
        .left_0()
        .w(size.width)
        .h(size.height)
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .opacity(0.0)
                .child(AnyView::from(view).cached(div().size_full().style().clone())),
        )
        .child(div().id("warm-shield").absolute().inset_0().occlude())
        .into_any_element()
}

/// The next page of `queue` to warm, never `shown`, the page on show (it
/// was switched to while it waited): it is drawn in its slot already, and
/// a transparent copy of the same view in the same frame is at best wasted
/// work.
pub(crate) fn next(queue: &mut Vec<pages::Page>, shown: pages::Page) -> Option<pages::Page> {
    let page = queue.pop()?;
    if page == shown {
        queue.pop()
    } else {
        Some(page)
    }
}

impl Console {
    /// Queue every other page the user may open for warming.
    pub(crate) fn warm_up(&mut self) {
        self.warm = pages::PAGES
            .iter()
            .rev()
            .filter(|spec| spec.page != self.page && pages::opens(spec, self.role()))
            .map(|spec| spec.page)
            .collect();
        self.meter.borrow_mut().set_warming(!self.warm.is_empty());
    }

    /// The page view to draw hidden in this frame, if any are left; asks
    /// for the next frame while more wait. Before the console shows (a
    /// stress run signing in) nothing is warmed and the warm-up goes on.
    pub(crate) fn warm_step(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CachedView>> {
        if self.phase != Phase::Console {
            return None;
        }
        let Some(page) = next(&mut self.warm, self.page) else {
            self.meter.borrow_mut().set_warming(false);
            return None;
        };
        // Drawn transparent, its cached frame is not the one to replay: the
        // switch to it notifies the console, so its view draws afresh in
        // the page slot.
        window.request_animation_frame();
        Some(self.page_view(page, cx))
    }
}
