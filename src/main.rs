//! Command line entry point.

use std::{path::Path, process::ExitCode, sync::atomic::AtomicBool};

use structured_light::{
    capture::{Set, camera, monitor},
    error::{Error, Result},
    export, photometric,
    synth::{self, Scene},
    ui,
};

/// Shown for unknown commands and arguments.
const USAGE: &str = "usage:
  structured-light                                     open the application
  structured-light devices                             list cameras and monitors
  structured-light simulate <sphere|relief> <folder>   render a synthetic capture
  structured-light solve <capture> <folder>            reconstruct a capture without the UI";

/// Runs the requested command and reports failure through the exit code.
fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let outcome = match arguments[..] {
        [] => ui::run().map_err(|error| error.to_string()),
        ["devices"] => devices().map_err(|error| error.to_string()),
        ["simulate", scene, folder] => {
            simulate(scene, Path::new(folder)).map_err(|e| e.to_string())
        }
        ["solve", capture, folder] => {
            solve(Path::new(capture), Path::new(folder)).map_err(|e| e.to_string())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Lists the devices that can be used.
fn devices() -> Result<()> {
    for camera in camera::list() {
        println!("camera   {}  {}", camera.path.display(), camera.name);
    }
    for monitor in monitor::list()? {
        println!("monitor  {}  {}", monitor.name, monitor.describe());
    }

    Ok(())
}

/// Renders the scene called `name` into `folder`.
fn simulate(name: &str, folder: &Path) -> Result<()> {
    let scene = Scene::ALL
        .into_iter()
        .find(|scene| scene.name() == name)
        .ok_or_else(|| Error::Unsolvable(format!("unknown scene {name:?}\n{USAGE}")))?;

    synth::render(scene).save(folder)
}

/// Reconstructs the capture in `folder` and exports the result.
fn solve(capture: &Path, folder: &Path) -> Result<()> {
    let set = Set::load(capture)?;
    let surface = photometric::solve(
        &set,
        &photometric::Settings::default(),
        &AtomicBool::new(false),
        &|share| eprintln!("{:3.0} %", share * 100.0),
    )?;

    export::save(&surface, folder)
}
