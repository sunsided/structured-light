//! Renders every screen state off-screen and compares it with the approved image.
//!
//! After an intended change, run the tests with `UPDATE_SNAPSHOTS=1` and look at the new images.

use std::time::{Duration, Instant};

use egui_kittest::{Harness, SnapshotResults};
use structured_light::{
    capture::{
        camera::{self, Frame},
        monitor::Monitor,
    },
    synth::Scene,
    ui::{MIN_SIZE, app::App, app::Screen, theme},
};

/// Draws `app` in a window of the minimum size.
fn harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(MIN_SIZE)
        .wgpu()
        .build_eframe(|creation| {
            theme::install(&creation.egui_ctx);
            app
        })
}

/// Every screen has a presentable state before there is any data.
#[test]
fn empty_screens() {
    let mut results = SnapshotResults::new();

    for screen in Screen::ALL {
        let mut app = App::default();
        app.screen = screen;
        let mut harness = harness(app);
        harness.run();
        harness.snapshot(format!("empty_{}", screen.label().to_lowercase()));
        results.extend(harness.take_snapshot_results());
    }
}

/// A failure is shown above the content with a way to dismiss it.
#[test]
fn error_state() {
    let mut app = App::default();
    app.screen = Screen::Results;
    app.results
        .fail("cannot access /captures/vase/capture.toml: No such file or directory");
    let mut harness = harness(app);
    harness.run();

    harness.snapshot("error_results");
}

/// A solved capture fills the Results screen with maps and figures.
#[test]
fn solved_state() {
    let mut app = App::default();
    app.screen = Screen::Results;
    let mut harness = harness(app);
    harness.run();
    let context = harness.ctx.clone();
    harness
        .state_mut()
        .results
        .simulate(&context, Scene::Relief);

    let deadline = Instant::now() + Duration::from_secs(300);
    while harness.state().results.is_busy() {
        assert!(Instant::now() < deadline, "the solver did not finish");
        std::thread::sleep(Duration::from_millis(50));
        harness.step();
    }
    harness.run();

    harness.snapshot("solved_results");
}

/// Devices are listed, and the live image marks its overexposed part.
#[test]
fn live_setup() {
    let mut app = App::default();
    app.setup.cameras = vec![camera::Info {
        path: "/dev/video4".into(),
        name: "Microsoft LifeCam Studio".to_owned(),
        bus: String::new(),
    }];
    app.setup.monitors = vec![Monitor {
        name: "DP-3".to_owned(),
        width_px: 5120,
        height_px: 1440,
        width_mm: 1198.0,
        height_mm: 337.0,
    }];
    let mut harness = harness(app);

    let ramp = |pixel: usize| u8::try_from(16 + (pixel % camera::WIDTH) * 224 / camera::WIDTH);
    let frame = Frame {
        luma: (0..camera::WIDTH * camera::HEIGHT)
            .map(|pixel| ramp(pixel).expect("the ramp ends at 240"))
            .collect(),
        width: camera::WIDTH,
        at: Instant::now(),
        sequence: 0,
    };
    let context = harness.ctx.clone();
    harness.state_mut().setup.show_frame(&context, &frame);
    harness.run();

    harness.snapshot("live_setup");
}
