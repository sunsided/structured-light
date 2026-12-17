//! The desktop application.
//!
//! The UI thread only draws. Solving and file access run in a [`worker::Job`], which reports back
//! through a channel.

pub mod app;
pub mod calibrate;
pub mod capture;
pub mod log_view;
pub mod mesh_view;
pub mod pattern_window;
pub mod results;
pub mod setup;
pub mod theme;
pub mod viewer;
pub mod widgets;
pub mod worker;

use eframe::{
    EframeWinitApplication, UserEvent,
    egui::{ViewportBuilder, vec2},
};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::WindowId,
};

use pattern_window::Outputs;

/// Smallest window in which every screen fits, in logical pixels.
pub const MIN_SIZE: [f32; 2] = [1180.0, 720.0];

/// Opens the main window and runs until it is closed.
///
/// # Errors
///
/// Returns an error if no window or graphics device is available.
pub fn run() -> eframe::Result {
    log_view::install();

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Structured Light")
            .with_app_id("structured-light")
            .with_inner_size(vec2(1360.0, 840.0))
            .with_min_inner_size(MIN_SIZE),
        dithering: false,
        ..Default::default()
    };
    let events = EventLoop::<UserEvent>::with_user_event().build()?;
    events.set_control_flow(ControlFlow::Wait);

    let outputs = Outputs::default();
    let shared = outputs.clone();
    let app = eframe::create_native(
        "structured-light",
        options,
        Box::new(|creation| {
            theme::install(&creation.egui_ctx);
            Ok(Box::new(app::App::connected(
                shared,
                creation.wgpu_render_state.clone(),
            )))
        }),
        &events,
    );
    events.run_app(&mut Watcher { app, outputs })?;

    Ok(())
}

/// Passes all events on to the application and keeps track of the desktop's monitors, which egui
/// addresses by index but does not name.
struct Watcher<'a> {
    /// The application.
    app: EframeWinitApplication<'a>,
    /// Receives the monitor names.
    outputs: Outputs,
}

impl Watcher<'_> {
    /// Publishes the current monitor names.
    fn look(&self, events: &ActiveEventLoop) {
        let names = events
            .available_monitors()
            .map(|monitor| monitor.name().unwrap_or_default());
        self.outputs.set(names.collect());
    }
}

impl ApplicationHandler<UserEvent> for Watcher<'_> {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.look(events);
        self.app.resumed(events);
    }

    fn window_event(&mut self, events: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        self.look(events);
        self.app.window_event(events, window, event);
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(events, cause);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(events, event);
    }

    fn device_event(&mut self, events: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        self.app.device_event(events, device, event);
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        self.app.about_to_wait(events);
    }

    fn suspended(&mut self, events: &ActiveEventLoop) {
        self.app.suspended(events);
    }

    fn exiting(&mut self, events: &ActiveEventLoop) {
        self.app.exiting(events);
    }

    fn memory_warning(&mut self, events: &ActiveEventLoop) {
        self.app.memory_warning(events);
    }
}
