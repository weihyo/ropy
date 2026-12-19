//! Opt-in Wayland `wp_presentation` feedback observer for activation tracing.
//!
//! Only instantiated when `ROPY_TRACE_ACTIVATION` is enabled on a Wayland session.

use std::rc::Rc;

use gpui_kit::{Global, Window};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use thiserror::Error;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::{Backend, ObjectId},
    protocol::{wl_registry, wl_surface::WlSurface},
};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, WpPresentationFeedback},
};

use crate::gui::activation_trace::ActivationSpan;

#[derive(Debug, Error)]
pub(crate) enum PresentationError {
    #[error("native window handle unavailable: {0}")]
    Handle(#[from] raw_window_handle::HandleError),
    #[error("window does not have a Wayland surface")]
    NotWayland,
    #[error("invalid Wayland object: {0}")]
    InvalidObject(#[from] wayland_client::backend::InvalidId),
    #[error("failed to discover wp_presentation: {0}")]
    Dispatch(#[from] wayland_client::DispatchError),
    #[error("failed to flush Wayland presentation request: {0}")]
    Flush(#[from] wayland_client::backend::WaylandError),
    #[error("compositor does not support wp_presentation")]
    Unsupported,
}

/// Own a `wp_presentation` proxy and private event queue on GPUI's Wayland display.
pub(crate) struct PresentationTracker {
    proxy: WpPresentation,
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    _platform: Rc<dyn gpui_kit::Platform>,
}

impl std::fmt::Debug for PresentationTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresentationTracker")
            .field("clock_id", &self.state.clock_id)
            .field("pending", &self.state.pending)
            .finish_non_exhaustive()
    }
}

impl Global for PresentationTracker {}

impl PresentationTracker {
    pub(crate) fn new(
        window: &Window,
        platform: Rc<dyn gpui_kit::Platform>,
    ) -> Result<Self, PresentationError> {
        let RawDisplayHandle::Wayland(display) = window.display_handle()?.as_raw() else {
            return Err(PresentationError::NotWayland);
        };
        // SAFETY: the retained platform owns this live libwayland display. The
        // foreign backend neither owns nor disconnects it and is dropped first.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let mut queue = connection.new_event_queue();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut state = State::default();
        let result = queue.roundtrip(&mut state);
        connection.backend().destroy_object(&registry.id())?;
        result?;
        let proxy = state
            .presentation
            .take()
            .ok_or(PresentationError::Unsupported)?;
        // One more roundtrip ensures `wp_presentation.clock_id` is received.
        queue.roundtrip(&mut state)?;
        Ok(Self {
            proxy,
            connection,
            queue,
            state,
            _platform: platform,
        })
    }

    pub(crate) fn request_feedback(
        &mut self,
        window: &Window,
        span: ActivationSpan,
    ) -> Result<(), PresentationError> {
        let RawWindowHandle::Wayland(handle) = HasWindowHandle::window_handle(window)?.as_raw()
        else {
            return Err(PresentationError::NotWayland);
        };
        // SAFETY: the live window owns this surface on the retained platform.
        // The proxy is borrowed only for this request and is never destroyed.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast())? };
        let surface = WlSurface::from_id(&self.connection, id)?;
        let _feedback = self.proxy.feedback(&surface, &self.queue.handle(), span);
        self.state.pending = self.state.pending.saturating_add(1);
        self.connection.flush()?;
        Ok(())
    }

    pub(crate) fn dispatch_pending(&mut self) -> usize {
        let _ = self.queue.dispatch_pending(&mut self.state);
        self.state.pending
    }
}

impl Drop for PresentationTracker {
    fn drop(&mut self) {
        self.proxy.destroy();
        let _ = self.connection.flush();
    }
}

#[derive(Default)]
struct State {
    presentation: Option<WpPresentation>,
    clock_id: u32,
    pending: usize,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == WpPresentation::interface().name
        {
            state.presentation = Some(registry.bind(name, 1, queue, ()));
        }
    }
}

impl Dispatch<WpPresentation, ()> for State {
    fn event(
        state: &mut Self,
        _: &WpPresentation,
        event: wp_presentation::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.clock_id = clk_id;
        }
    }
}

impl Dispatch<WpPresentationFeedback, ActivationSpan> for State {
    fn event(
        state: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        span: &ActivationSpan,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                ..
            } => {
                state.pending = state.pending.saturating_sub(1);
                let tv_sec = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                let presented_ns = tv_sec
                    .saturating_mul(1_000_000_000)
                    .saturating_add(u64::from(tv_nsec));
                span.presented(presented_ns, state.clock_id, refresh, false);
            }
            wp_presentation_feedback::Event::Discarded => {
                state.pending = state.pending.saturating_sub(1);
                span.presented(
                    crate::gui::activation_trace::monotonic_ns(),
                    state.clock_id,
                    0,
                    true,
                );
            }
            _ => {}
        }
    }
}
