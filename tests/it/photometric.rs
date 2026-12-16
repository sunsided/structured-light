//! Photometric stereo against shapes with a known surface.

use std::sync::atomic::AtomicBool;

use structured_light::{
    capture::Set,
    error::Error,
    export::Mesh,
    integrate,
    num::float,
    pattern::Grid,
    photometric::{self, Reconstruction, Settings},
    synth::{self, Scene},
};

/// Deviation of a reconstruction from the true surface.
#[derive(Debug)]
struct Accuracy {
    /// Median angle between found and true normal, in degrees.
    median_normal: f64,
    /// Root mean square depth error in millimetres.
    depth_rms: f64,
    /// Share of the truly visible pixels that were reconstructed.
    coverage: f64,
}

/// Solves a capture with the given number of refinement rounds.
fn solve(set: &Set, refinements: usize) -> Reconstruction {
    let settings = Settings {
        refinements,
        ..Settings::default()
    };

    photometric::solve(set, &settings, &AtomicBool::new(false), &|_| {})
        .expect("the simulated capture is solvable")
}

/// Compares a reconstruction with the scene it was rendered from.
fn accuracy(surface: &Reconstruction, scene: Scene) -> Accuracy {
    let truth = synth::visible(scene, &surface.camera);
    let (mut angles, mut squares) = (Vec::new(), 0.0);

    for (pixel, truth) in truth.iter().enumerate() {
        if let (Some(point), Some(truth)) = (surface.point(pixel), truth) {
            let cosine = surface.normals[pixel].dot(&truth.normal).clamp(-1.0, 1.0);
            angles.push(cosine.acos().to_degrees());
            squares += (point.z - truth.point.z).powi(2);
        }
    }
    angles.sort_by(f64::total_cmp);

    Accuracy {
        median_normal: angles[angles.len() / 2],
        depth_rms: (squares / float(angles.len())).sqrt(),
        coverage: float(angles.len()) / float(truth.iter().flatten().count()),
    }
}

/// Near-field refinement recovers the sphere and clearly beats the distant-light assumption.
#[test]
fn sphere_is_recovered() {
    let set = synth::render(Scene::Sphere);
    let distant = accuracy(&solve(&set, 0), Scene::Sphere);
    let refined = accuracy(&solve(&set, 3), Scene::Sphere);
    println!("distant {distant:?}\nrefined {refined:?}");

    assert!(refined.median_normal < 1.5, "{refined:?}");
    assert!(
        refined.median_normal < distant.median_normal / 2.0,
        "{distant:?}"
    );
    assert!(refined.depth_rms < 0.5, "{refined:?}");
    assert!(refined.coverage > 0.85, "{refined:?}");
}

/// A change of albedo must not show up as a change of shape.
#[test]
fn relief_is_independent_of_albedo() {
    let surface = solve(&synth::render(Scene::Relief), 3);
    let relief = accuracy(&surface, Scene::Relief);
    println!("{relief:?}");

    assert!(relief.median_normal < 1.5, "{relief:?}");
    assert!(relief.depth_rms < 0.5, "{relief:?}");
}

/// Half as many lights, as used for people, still give an accurate surface.
#[test]
fn fast_grid_is_sufficient() {
    let set = synth::render_with(Scene::Sphere, Grid::FAST);
    let sphere = accuracy(&solve(&set, 3), Scene::Sphere);
    println!("fast {sphere:?}");

    assert!(sphere.median_normal < 1.5, "{sphere:?}");
    assert!(sphere.depth_rms < 0.5, "{sphere:?}");
}

/// With exact normals, integration alone is accurate on a mask that is not rectangular.
#[test]
fn integration_is_accurate() {
    let camera = synth::setup(400.0).camera.ideal();
    let truth = synth::visible(Scene::Relief, &camera);
    let mask: Vec<bool> = truth.iter().map(Option::is_some).collect();
    let normals: Vec<_> = truth
        .iter()
        .map(|hit| hit.map_or_else(Default::default, |hit| hit.normal))
        .collect();
    let seed = integrate::central_pixel(&mask, camera.width).expect("the disc is visible");
    let seed_depth = truth[seed].expect("the seed is inside the mask").point.z;

    let depth = integrate::depth(&normals, &mask, &camera, (seed, seed_depth), &[]);
    let (mut squares, mut count) = (0.0, 0.0);
    for (depth, truth) in depth.iter().zip(&truth) {
        if let Some(truth) = truth {
            squares += (depth - truth.point.z).powi(2);
            count += 1.0;
        }
    }

    let rms = f64::sqrt(squares / count);
    assert!(rms < 0.05, "depth error {rms} mm");
}

/// Saving and loading keeps the metadata and, to storage precision, the images.
#[test]
fn capture_survives_storage() {
    let folder = std::env::temp_dir().join(format!("structured-light-{}", std::process::id()));
    let set = synth::render(Scene::Sphere);
    set.save(&folder).expect("the temporary folder is writable");
    let restored = Set::load(&folder).expect("the capture was just written");
    std::fs::remove_dir_all(&folder).expect("the folder was just created");

    assert_eq!(restored.info, set.info);
    for (restored, original) in restored.images.iter().zip(&set.images) {
        let worst = restored
            .data
            .iter()
            .zip(&original.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.01, "a sample changed by {worst} levels");
    }
}

/// Dark images and a set cancel flag are reported instead of giving an empty surface.
#[test]
fn failures_are_reported() {
    let mut set = synth::render(Scene::Sphere);
    let settings = Settings::default();

    let cancelled = photometric::solve(&set, &settings, &AtomicBool::new(true), &|_| {});
    assert!(matches!(cancelled, Err(Error::Cancelled)));

    for image in &mut set.images {
        image.data.fill(16.0);
    }
    let dark = photometric::solve(&set, &settings, &AtomicBool::new(false), &|_| {});
    assert!(matches!(dark, Err(Error::Unsolvable(_))));
}

/// Mesh triangles wind counter-clockwise when seen from outside, matching the normals.
#[test]
fn mesh_winding_matches_normals() {
    let mesh = Mesh::new(&solve(&synth::render(Scene::Sphere), 1));
    let [a, b, c] = mesh.triangles[mesh.triangles.len() / 2]
        .map(|vertex| nalgebra::Vector3::from(mesh.positions[vertex as usize]));
    let normal =
        nalgebra::Vector3::from(mesh.normals[mesh.triangles[mesh.triangles.len() / 2][0] as usize]);

    assert!((b - a).cross(&(c - a)).dot(&normal) > 0.0);
}
