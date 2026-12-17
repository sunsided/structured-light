# structured-light

3D reconstruction with an ultrawide monitor as a programmable light and a webcam as the sensor.

The monitor lights the subject from one screen region at a time while the webcam records each
frame. Photometric stereo turns the shading differences into surface normals and albedo, and a
perspective Poisson integration turns the normals into depth and a mesh. Everything is pure Rust:
no OpenCV, no Python.

![Reconstruction in the 3D view](tests/snapshots/solved_3d.png)

## Status

| Milestone | State |
|---|---|
| Synthetic photometric stereo, end to end | done |
| Camera and monitor I/O, pattern window, live preview, latency test | done |
| First real scans with ruler pose and nominal lens | done |
| Interactive 3D view, PLY and OBJ export | done |
| Lens and camera response calibration without printed targets | done, synthetic tests only |
| Screen pose and light calibration from a reference sphere | open |
| Phase-measuring deflectometry for glossy objects | open |

## Hardware

Developed on Linux with:

- a 3800R curved 5120x1440 ultrawide (1198 x 337 mm) as the light source,
- a Microsoft LifeCam Studio or the built-in laptop webcam (V4L2, YUYV) as the sensor,
- the laptop panel as the second screen for the control window and the calibration board.

Monitor sizes and native modes are read from DRM and EDID at run time. Other monitors and V4L2
cameras with manual exposure should work but are untested.

## Usage

```sh
cargo run --release                                    # open the application
cargo run --release -- devices                         # list cameras and monitors
cargo run --release -- simulate <sphere|relief> <dir>  # render a synthetic capture
cargo run --release -- solve <capture> <dir>           # reconstruct a capture without the UI
```

In the application:

1. **Setup**: pick the camera and the pattern monitor, press Identify, lock the camera controls,
   auto-expose and measure the display latency.
2. **Calibrate** (optional, LifeCam only for the lens):
   - *Lens*: unclip the webcam and hold it 25 to 50 cm in front of the laptop screen while it
     shows a checkerboard. Follow the hints below the board until 12 views are collected.
   - *Response*: aim the camera at any still, matte scene 30 to 60 cm away in a dark room.
3. **Capture**: measure the camera and screen placement with a ruler, then scan in a dark room.
   Accurate measurements matter most for the depth of the result.
4. **Results**: inspect normals, albedo, depth and the 3D view, then export.

Captures and calibrations are stored in `$XDG_DATA_HOME/structured-light`
(usually `~/.local/share/structured-light`). Each export writes `mesh.ply`, `mesh.obj`,
`depth.png`, `albedo.png` and `normals.png`.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo doc --no-deps --document-private-items
```

The tests run without hardware: a simulator renders the curved screen, lens distortion, camera
response, limited-range 8-bit output, noise, latency and stale frames. UI snapshots live in
`tests/snapshots`; refresh them with `UPDATE_SNAPSHOTS=1 cargo test`.

## License

Licensed under the [European Union Public Licence v1.2](LICENSE) (EUPL-1.2).

The bundled Inter font is licensed under the SIL Open Font License, see
`assets/fonts/Inter-LICENSE.txt`.
