//! Lens calibration from rendered views of the board, through the real corner detector.

use std::{sync::Arc, time::Instant};

use nalgebra::{Rotation3, Vector3};
use structured_light::{
    calibrate::lens::{self, COLUMNS, Collection, ROWS, Verdict, View},
    capture::{camera::Frame, rig::Rig},
    error::{Error, Result},
    geometry::{Intrinsics, Vec3},
    num::float,
    pattern::Pattern,
    synth::board,
};

/// Edge length of a square on the laptop panel, in millimetres.
const SQUARE: f64 = 17.75;

/// A webcam with noticeable barrel distortion and an off-centre principal point.
const TRUTH: Intrinsics = Intrinsics {
    width: 1280,
    height: 720,
    fx: 940.0,
    fy: 940.0,
    cx: 652.0,
    cy: 351.0,
    k1: -0.12,
    k2: 0.05,
};

/// Renders the board turned by `yaw` and `pitch` degrees, its centre at `target`, with the noise
/// of `seed`.
fn image(yaw: f64, pitch: f64, target: Vec3, seed: usize) -> Vec<u8> {
    let rotation = Rotation3::from_axis_angle(&Vector3::y_axis(), yaw.to_radians())
        * Rotation3::from_axis_angle(&Vector3::x_axis(), pitch.to_radians());
    let centre = Vec3::new(float(COLUMNS), float(ROWS), 0.0) * SQUARE / 2.0;
    let translation = target - rotation * centre;

    board::render(&TRUTH, &rotation, &translation, SQUARE, seed)
}

/// Twelve images at various angles and places, as a user would hold the laptop.
fn images() -> Vec<Vec<u8>> {
    [
        (0.0, 0.0, Vec3::new(0.0, 0.0, 330.0)),
        (-30.0, 0.0, Vec3::new(-60.0, 0.0, 340.0)),
        (30.0, 0.0, Vec3::new(60.0, 10.0, 340.0)),
        (0.0, -30.0, Vec3::new(0.0, -40.0, 330.0)),
        (0.0, 30.0, Vec3::new(10.0, 40.0, 330.0)),
        (-20.0, -20.0, Vec3::new(-90.0, -50.0, 380.0)),
        (20.0, 20.0, Vec3::new(90.0, 50.0, 380.0)),
        (20.0, -20.0, Vec3::new(80.0, -50.0, 360.0)),
        (-20.0, 20.0, Vec3::new(-80.0, 50.0, 360.0)),
        (10.0, -10.0, Vec3::new(0.0, 0.0, 280.0)),
        (-15.0, 25.0, Vec3::new(40.0, -30.0, 420.0)),
        (25.0, 10.0, Vec3::new(-40.0, 30.0, 400.0)),
    ]
    .into_iter()
    .map(|(yaw, pitch, target)| image(yaw, pitch, target, 0))
    .collect()
}

/// The images of [`images`] with their corners detected.
fn views() -> Vec<View> {
    images()
        .iter()
        .map(|image| {
            lens::detect(image, TRUTH.width, TRUTH.height, SQUARE).expect("the board is found")
        })
        .collect()
}

/// Rendered views through the detector recover the lens closely.
#[test]
fn lens_is_recovered() {
    let views = views();
    let lens = lens::solve(&views, TRUTH.width, TRUTH.height).expect("the views suffice");
    let camera = lens.camera;
    println!("{lens:?}");

    assert!((camera.fx / TRUTH.fx - 1.0).abs() < 0.005, "{camera:?}");
    assert!((camera.fy / TRUTH.fy - 1.0).abs() < 0.005, "{camera:?}");
    assert!((camera.cx - TRUTH.cx).abs() < 2.0, "{camera:?}");
    assert!((camera.cy - TRUTH.cy).abs() < 2.0, "{camera:?}");
    assert!((camera.k1 - TRUTH.k1).abs() < 0.02, "{camera:?}");
    assert!(lens.rms < 0.5, "{lens:?}");
}

/// Views count only when the board is still, and only once per angle; the collection asks for
/// more until both axes are tilted.
#[test]
fn collection_wants_still_varied_views() {
    let views = views();
    let mut collection = Collection::new(TRUTH.width, TRUTH.height);

    assert_eq!(collection.consider(views[0].clone()), Verdict::Moving);
    assert_eq!(collection.consider(views[0].clone()), Verdict::Added);
    assert_eq!(collection.consider(views[0].clone()), Verdict::Similar);
    assert!(collection.advice().is_some());

    for view in &views[1..] {
        collection.consider(view.clone());
        collection.consider(view.clone());
    }
    assert_eq!(collection.views().len(), views.len());
    assert_eq!(collection.advice(), None);
}

/// A camera held still at each of a list of poses for two images, in turn.
struct Poses {
    /// The images, each delivered twice.
    images: Vec<Vec<u8>>,
    /// Images delivered so far.
    delivered: usize,
    /// Patterns shown.
    shown: Vec<Pattern>,
    /// Every change between automatic and manual exposure.
    automatic: Vec<bool>,
    /// Number of images after which the user cancels.
    cancel_after: usize,
}

impl Rig for Poses {
    fn show(&mut self, pattern: Pattern) -> Result<Instant> {
        self.shown.push(pattern);
        Ok(Instant::now())
    }

    fn frame(&mut self, _after: Instant) -> Result<Arc<Frame>> {
        if self.delivered == self.cancel_after {
            return Err(Error::Cancelled);
        }
        let image = &self.images[(self.delivered / 2) % self.images.len()];
        self.delivered += 1;

        Ok(Arc::new(Frame {
            luma: image.clone(),
            width: TRUTH.width,
            at: Instant::now(),
            sequence: u32::try_from(self.delivered).expect("few images"),
        }))
    }

    fn set_exposure(&mut self, _exposure: i64) {}

    fn set_automatic_exposure(&mut self, automatic: bool) {
        self.automatic.push(automatic);
    }
}

/// Collecting shows the board and stops once every pose has been seen still.
#[test]
fn collects_until_views_suffice() {
    let mut rig = poses(usize::MAX);

    let views = lens::collect(&mut rig, SQUARE, &|_| {}, &|_| {}).expect("the poses suffice");

    assert_eq!(rig.shown, [Pattern::Board]);
    assert_eq!(views.len(), lens::VIEWS);
    assert_eq!(rig.automatic, [true, false]);
}

/// The camera returns to manual exposure also when the user cancels.
#[test]
fn cancelling_restores_manual_exposure() {
    let mut rig = Poses {
        images: vec![vec![0; TRUTH.width * TRUTH.height]],
        ..poses(3)
    };

    let outcome = lens::collect(&mut rig, SQUARE, &|_| {}, &|_| {});

    assert!(matches!(outcome, Err(Error::Cancelled)));
    assert_eq!(rig.automatic, [true, false]);
}

/// A rig that holds the camera still at every pose of [`images`] and cancels after
/// `cancel_after` images.
fn poses(cancel_after: usize) -> Poses {
    Poses {
        images: images(),
        delivered: 0,
        shown: Vec::new(),
        automatic: Vec::new(),
        cancel_after,
    }
}

/// Sensor noise and a corner lost at the edge do not count as movement.
#[test]
fn noise_and_lost_corners_count_as_still() {
    let pose = (20.0, -10.0, Vec3::new(30.0, 20.0, 330.0));
    let detect = |seed| {
        let image = image(pose.0, pose.1, pose.2, seed);
        lens::detect(&image, TRUTH.width, TRUTH.height, SQUARE).expect("the board is found")
    };
    let (first, mut second) = (detect(1), detect(2));
    second.corners.pop();

    let mut collection = Collection::new(TRUTH.width, TRUTH.height);
    assert_eq!(collection.consider(first), Verdict::Moving);
    assert_eq!(collection.consider(second), Verdict::Added);
}
