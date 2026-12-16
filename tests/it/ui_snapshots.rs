//! Renders every screen state off-screen and compares it with the approved image.
//!
//! After an intended change, run the tests with `UPDATE_SNAPSHOTS=1` and look at the new images.

use std::time::{Duration, Instant};

use eframe::egui::{Event, Modifiers, PointerButton, pos2};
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
fn harness(mut app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(MIN_SIZE)
        .wgpu()
        .build_eframe(|creation| {
            theme::install(&creation.egui_ctx);
            if let Some(gpu) = creation.wgpu_render_state.clone() {
                app.results.enable_3d(gpu);
            }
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

/// A solved capture appears in 3D, as maps and with its figures.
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
    harness.snapshot("solved_3d");
    assert_drag_turns_view(&mut harness);

    harness.state_mut().results.show_normals();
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

/// Drags across the 3D view and checks that the picture changes.
fn assert_drag_turns_view(harness: &mut Harness<'_, App>) {
    let (from, to) = (pos2(500.0, 400.0), pos2(650.0, 400.0));
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let before = harness.render().expect("rendering works");

    for event in [
        Event::PointerMoved(from),
        button(from, true),
        Event::PointerMoved(to),
        button(to, false),
        Event::PointerGone,
    ] {
        harness.event(event);
        harness.step();
    }
    harness.run();

    let after = harness.render().expect("rendering works");
    let changed = before
        .enumerate_pixels()
        .filter(|(x, y, pixel)| *pixel != after.get_pixel(*x, *y))
        .count();
    assert!(changed > 10_000, "only {changed} pixels changed");
}
