//! Shows a reconstruction as maps, and solves and exports it.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{
    Color32, ColorImage, Context, Margin, Panel, Rect, RichText, Slider, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use eframe::egui_wgpu::RenderState;
use egui_phosphor::regular as icon;

use super::{
    mesh_view::{MeshView, Shading},
    theme,
    viewer::Viewer,
    widgets,
    worker::{Handle, Job},
};
use crate::{
    capture::Set,
    error::{Error, Result},
    export::{self, Mesh},
    num::{float, index, level8, single},
    photometric::{self, Reconstruction, Settings},
    raster::Raster,
    synth::{self, Scene},
};

/// Width of the inspector in points.
const INSPECTOR_WIDTH: f32 = 320.0;

/// Which map is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Map {
    /// Surface orientation.
    Normals,
    /// Reflectance.
    Albedo,
    /// Distance.
    Depth,
    /// Misfit of the shading.
    Residual,
}

impl Map {
    /// All maps in the order of the tabs.
    const ALL: [Self; 4] = [Self::Normals, Self::Albedo, Self::Depth, Self::Residual];

    /// Label of the tab.
    fn label(self) -> &'static str {
        match self {
            Self::Normals => "Normals",
            Self::Albedo => "Albedo",
            Self::Depth => "Depth",
            Self::Residual => "Residual",
        }
    }

    /// One sentence on how to read the map.
    fn explanation(self) -> &'static str {
        match self {
            Self::Normals => "Red points right, green up, blue towards the camera.",
            Self::Albedo => "Reflectance without shading.",
            Self::Depth => "Bright is near, dark is far.",
            Self::Residual => "Bright areas do not shade like a matte surface.",
        }
    }
}

/// What the main area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// The surface in 3D.
    Solid,
    /// One of its maps.
    Flat(Map),
}

/// A capture with its reconstruction, ready to be drawn.
struct Solved {
    /// Where the capture came from.
    name: String,
    /// The images, kept for solving again with other settings.
    set: Arc<Set>,
    /// The result.
    surface: Arc<Reconstruction>,
    /// The surface as triangles.
    mesh: Mesh,
    /// Summary numbers for the inspector.
    summary: Summary,
    /// One texture per entry of [`Map::ALL`].
    textures: [TextureHandle; 4],
    /// Zoom and position, shared by all maps so that they can be compared.
    viewer: Viewer,
}

/// Key figures of a reconstruction.
struct Summary {
    /// Number of reconstructed pixels.
    pixels: usize,
    /// Smallest and largest depth in millimetres.
    depth: (f64, f64),
    /// Median relative misfit.
    residual: f64,
    /// Bounding box in image pixels.
    bounds: Rect,
}

/// What a finished job delivers.
enum Outcome {
    /// A capture was solved.
    Solved(Box<Solved>),
    /// Files were written to the folder.
    Exported(PathBuf),
}

/// State of the Results screen.
pub struct Results {
    /// The current reconstruction.
    solved: Option<Box<Solved>>,
    /// Work in progress.
    job: Option<Job<Outcome>>,
    /// Message of the last failure, until dismissed.
    failure: Option<String>,
    /// Folder of the last export, until something else happens.
    exported: Option<PathBuf>,
    /// Solver settings for the next run.
    settings: Settings,
    /// The selected tab.
    view: View,
    /// The 3D view, if graphics hardware is available.
    solid: Option<MeshView>,
}

impl Default for Results {
    fn default() -> Self {
        Self {
            solved: None,
            job: None,
            failure: None,
            exported: None,
            settings: Settings::default(),
            view: View::Solid,
            solid: None,
        }
    }
}

impl Results {
    /// Enables the 3D view.
    pub fn enable_3d(&mut self, gpu: RenderState) {
        self.solid = Some(MeshView::new(gpu));
    }

    /// Shows the surface normals instead of the 3D view.
    pub fn show_normals(&mut self) {
        self.view = View::Flat(Map::Normals);
    }

    /// Whether work is running in the background.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Shows `message` as the last failure.
    pub fn fail(&mut self, message: impl Into<String>) {
        self.failure = Some(message.into());
    }

    /// Asks for a capture folder and solves it.
    fn open(&mut self, context: &Context) {
        let settings = self.settings;
        self.start(context, "Opening capture", move |handle| {
            let folder = pick_folder("Open a capture folder")?;
            let set = Arc::new(Set::load(&folder)?);
            let name = folder.file_name().unwrap_or(folder.as_os_str());

            solve(name.to_string_lossy().into_owned(), set, settings, handle)
        });
    }

    /// Solves a capture that was just taken.
    pub fn solve_capture(&mut self, context: &Context, set: Set) {
        let settings = self.settings;
        self.start(context, "Solving", move |handle| {
            solve("New capture".to_owned(), Arc::new(set), settings, handle)
        });
    }

    /// Renders a synthetic capture and solves it.
    pub fn simulate(&mut self, context: &Context, scene: Scene) {
        let settings = self.settings;
        self.start(context, "Simulating and solving", move |handle| {
            let set = Arc::new(synth::render(scene));
            solve(format!("Simulated {}", scene.name()), set, settings, handle)
        });
    }

    /// Solves the current capture again with the current settings.
    fn solve_again(&mut self, context: &Context) {
        if let Some(solved) = &self.solved {
            let (name, set) = (solved.name.clone(), Arc::clone(&solved.set));
            let settings = self.settings;
            self.start(context, "Solving", move |handle| {
                solve(name, set, settings, handle)
            });
        }
    }

    /// Asks for a folder and writes the current reconstruction into it.
    fn export(&mut self, context: &Context) {
        if let Some(solved) = &self.solved {
            let surface = Arc::clone(&solved.surface);
            self.start(context, "Exporting", move |_| {
                let folder = pick_folder("Choose a folder for the exported files")?;
                export::save(&surface, &folder)?;
                Ok(Outcome::Exported(folder))
            });
        }
    }

    /// Replaces any running job.
    fn start(
        &mut self,
        context: &Context,
        title: &'static str,
        work: impl FnOnce(&Handle) -> Result<Outcome> + Send + 'static,
    ) {
        self.failure = None;
        self.exported = None;
        self.job = Some(Job::spawn(context, title, work));
    }

    /// Takes over the outcome of a finished job.
    fn poll(&mut self) {
        let Some(outcome) = self.job.as_ref().and_then(Job::poll) else {
            return;
        };

        self.job = None;
        match outcome {
            Ok(Outcome::Solved(solved)) => {
                log::info!(
                    "{}: {} points, median residual {:.2} %",
                    solved.name,
                    solved.summary.pixels,
                    solved.summary.residual * 100.0
                );
                if let Some(solid) = &mut self.solid {
                    solid.load(&solved.mesh);
                }
                self.solved = Some(solved);
            }
            Ok(Outcome::Exported(folder)) => {
                log::info!("exported to {}", folder.display());
                self.exported = Some(folder);
            }
            Err(Error::Cancelled) => {}
            Err(error) => {
                log::error!("{error}");
                self.failure = Some(error.to_string());
            }
        }
    }

    /// Draws the screen.
    pub fn show(&mut self, ui: &mut Ui) {
        self.poll();

        if let Some(failure) = &self.failure
            && widgets::error_banner(ui, failure)
        {
            self.failure = None;
        }

        if let Some(job) = &self.job {
            if widgets::busy_state(ui, job.title, job.progress()) {
                job.cancel();
            }
        } else if self.solved.is_some() {
            self.show_solved(ui);
        } else {
            self.show_empty(ui);
        }
    }

    /// Invites the user to open a capture.
    fn show_empty(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();

        widgets::empty_state(
            ui,
            icon::CUBE_FOCUS,
            "No reconstruction yet",
            "Open a capture folder, or try the solver on a simulated object.",
            |ui| {
                if widgets::primary_button(ui, icon::FOLDER_OPEN, "Open capture").clicked() {
                    self.open(&context);
                }
                for scene in Scene::ALL {
                    let label = format!("Simulate a {}", scene.name());
                    if widgets::ghost_button(ui, icon::SPARKLE, &label).clicked() {
                        self.simulate(&context, scene);
                    }
                }
            },
        );
    }

    /// Draws the inspector, the tabs and the selected map.
    fn show_solved(&mut self, ui: &mut Ui) {
        Panel::right("inspector")
            .exact_size(INSPECTOR_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(eframe::egui::Frame::new().inner_margin(Margin {
                left: 16,
                ..Margin::ZERO
            }))
            .show(ui, |ui| self.show_inspector(ui));

        ui.horizontal(|ui| {
            let maps = Map::ALL.map(|map| (View::Flat(map), map.label()));
            for (view, label) in [(View::Solid, "3D")].into_iter().chain(maps) {
                if widgets::tab(ui, label, view == self.view) {
                    self.view = view;
                }
            }
        });

        if let Some(solved) = &mut self.solved {
            match self.view {
                View::Solid => show_solid(ui, self.solid.as_mut()),
                View::Flat(map) => solved.show_map(ui, map),
            }
        }
    }

    /// Draws key figures, solver settings and actions.
    fn show_inspector(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        if let Some(solved) = &self.solved {
            widgets::card(ui, |ui| solved.summary.show(ui, &solved.name));
        }

        widgets::card(ui, |ui| {
            widgets::caption(ui, "SOLVER");
            let threshold = Slider::new(&mut self.settings.mask_threshold, 0.02..=0.8);
            widgets::labelled(ui, "Background threshold", threshold);
            let refinements = Slider::new(&mut self.settings.refinements, 0..=6);
            widgets::labelled(ui, "Near-field refinements", refinements);
            if widgets::ghost_button(ui, icon::ARROWS_CLOCKWISE, "Solve again").clicked() {
                self.solve_again(&context);
            }
        });

        ui.add_space(8.0);
        if widgets::primary_button(ui, icon::EXPORT, "Export mesh and maps").clicked() {
            self.export(&context);
        }
        if widgets::ghost_button(ui, icon::FOLDER_OPEN, "Open another capture").clicked() {
            self.open(&context);
        }
        if let Some(folder) = &self.exported {
            let text = format!("{}  Saved to {}", icon::CHECK_CIRCLE, folder.display());
            ui.label(RichText::new(text).color(theme::OK));
        }
    }
}

impl Solved {
    /// Draws one map with a line of readings below it.
    fn show_map(&mut self, ui: &mut Ui, map: Map) {
        /// Space for the line of readings.
        const FOOTER: f32 = 28.0;

        let size = vec2(
            single(float(self.surface.camera.width)),
            single(float(self.surface.camera.height)),
        );
        let position = Map::ALL.iter().position(|&candidate| candidate == map);
        let texture = self.textures[position.unwrap_or(0)].id();
        let view = ui.available_size() - vec2(0.0, FOOTER);

        let hovered = ui
            .allocate_ui(view, |ui| self.viewer.show(ui, texture, size))
            .inner
            .map(|at| index(f64::from(at.y)) * self.surface.camera.width + index(f64::from(at.x)));
        let text = hovered.and_then(|pixel| self.reading(pixel)).map_or_else(
            || RichText::new(map.explanation()).color(theme::MUTED),
            |reading| RichText::new(reading).monospace(),
        );
        ui.label(text);
    }

    /// Values at a pixel as text, or `None` outside the object.
    fn reading(&self, pixel: usize) -> Option<String> {
        let point = self.surface.point(pixel)?;
        let normal = self.surface.normals[pixel];

        Some(format!(
            "x {:7.2}  y {:7.2}  z {:7.2} mm   normal {:5.2} {:5.2} {:5.2}   albedo {:.2}",
            point.x,
            point.y,
            point.z,
            normal.x,
            normal.y,
            normal.z,
            self.surface.albedo.data[pixel]
        ))
    }
}

impl Summary {
    /// Measures a reconstruction.
    fn new(surface: &Reconstruction) -> Self {
        let pixels: Vec<usize> = (0..surface.mask.len())
            .filter(|&pixel| surface.mask[pixel])
            .collect();
        let mut residuals: Vec<f32> = pixels
            .iter()
            .map(|&pixel| surface.residual.data[pixel])
            .collect();
        residuals.sort_by(f32::total_cmp);

        let mut bounds = Rect::NOTHING;
        let mut depth = (f64::INFINITY, 0.0_f64);
        for &pixel in &pixels {
            let (column, row) = (pixel % surface.camera.width, pixel / surface.camera.width);
            bounds.extend_with(pos2(single(float(column)), single(float(row))));
            let value = f64::from(surface.depth.data[pixel]);
            depth = (depth.0.min(value), depth.1.max(value));
        }

        Self {
            pixels: pixels.len(),
            depth,
            residual: residuals
                .get(residuals.len() / 2)
                .map_or(0.0, |&value| f64::from(value)),
            bounds: bounds.expand(1.0),
        }
    }

    /// Draws the key figures.
    fn show(&self, ui: &mut Ui, name: &str) {
        widgets::caption(ui, "RECONSTRUCTION");
        ui.label(RichText::new(name).font(theme::semibold(16.0)));
        widgets::readout(ui, "Points", &self.pixels.to_string());
        widgets::readout(ui, "Nearest", &format!("{:.1} mm", self.depth.0));
        widgets::readout(ui, "Farthest", &format!("{:.1} mm", self.depth.1));
        widgets::readout(
            ui,
            "Median residual",
            &format!("{:.2} %", self.residual * 100.0),
        );
    }
}

/// Draws the 3D view with its options below it.
fn show_solid(ui: &mut Ui, solid: Option<&mut MeshView>) {
    /// Space for the options.
    const FOOTER: f32 = 44.0;

    let Some(solid) = solid else {
        ui.label(RichText::new("The 3D view needs graphics hardware.").color(theme::WARNING));
        return;
    };

    let space = ui.available_size() - vec2(0.0, FOOTER);
    ui.allocate_ui(space, |ui| solid.show(ui));
    ui.horizontal(|ui| {
        for (shading, label) in Shading::ALL {
            if widgets::tab(ui, label, shading == solid.shading) {
                solid.shading = shading;
            }
        }
        if ui.button(format!("{}  Reset", icon::HOUSE)).clicked() {
            solid.reset();
        }
        let hint = "Drag to turn, Shift-drag to move, scroll to zoom";
        ui.label(RichText::new(hint).small().color(theme::MUTED));
    });
}

/// Lets the user choose a folder. Blocks, so it must not run on the UI thread.
fn pick_folder(title: &str) -> Result<PathBuf> {
    rfd::FileDialog::new()
        .set_title(title)
        .pick_folder()
        .ok_or(Error::Cancelled)
}

/// Solves a capture and prepares everything needed to draw it.
fn solve(name: String, set: Arc<Set>, settings: Settings, handle: &Handle) -> Result<Outcome> {
    let surface = photometric::solve(&set, &settings, &handle.cancel, &|share| {
        handle.report(share);
    })?;
    let summary = Summary::new(&surface);
    let textures = Map::ALL.map(|map| handle.texture(map.label(), paint(&surface, &summary, map)));

    Ok(Outcome::Solved(Box::new(Solved {
        name,
        set,
        viewer: Viewer::new(summary.bounds),
        mesh: Mesh::new(&surface),
        surface: Arc::new(surface),
        summary,
        textures,
    })))
}

impl Handle {
    /// Uploads an image from a background thread.
    fn texture(&self, name: &str, image: ColorImage) -> TextureHandle {
        let sharp = TextureOptions {
            magnification: eframe::egui::TextureFilter::Nearest,
            ..TextureOptions::LINEAR
        };
        self.context().load_texture(name, image, sharp)
    }
}

/// Colours one map; the background stays black.
fn paint(surface: &Reconstruction, summary: &Summary, map: Map) -> ColorImage {
    /// Relative misfit drawn in the brightest colour.
    const WORST_RESIDUAL: f64 = 0.1;

    let (near, far) = summary.depth;
    let range = (far - near).max(f64::EPSILON);
    let at = |raster: &Raster, pixel: usize| f64::from(raster.data[pixel]);
    let colour = |pixel: usize| match map {
        Map::Normals => {
            let [red, green, blue] = export::normal_colour(&surface.normals[pixel]);
            Color32::from_rgb(red, green, blue)
        }
        Map::Albedo => Color32::from_gray(level8(
            at(&surface.albedo, pixel).max(0.0).powf(1.0 / 2.2) * 255.0,
        )),
        Map::Depth => ramp((far - at(&surface.depth, pixel)) / range),
        Map::Residual => ramp(at(&surface.residual, pixel) / WORST_RESIDUAL),
    };

    let pixels = (0..surface.mask.len())
        .map(|pixel| {
            if surface.mask[pixel] {
                colour(pixel)
            } else {
                Color32::BLACK
            }
        })
        .collect();

    ColorImage::new([surface.camera.width, surface.camera.height], pixels)
}

/// Single-hue colour scale of rising lightness for values from 0 to 1.
fn ramp(value: f64) -> Color32 {
    /// Colours at equal distances along the scale.
    const STOPS: [[f64; 3]; 4] = [
        [14.0, 34.0, 46.0],
        [24.0, 98.0, 128.0],
        [86.0, 194.0, 230.0],
        [228.0, 247.0, 253.0],
    ];

    let position = value.clamp(0.0, 1.0) * float(STOPS.len() - 1);
    let stop = index(position).min(STOPS.len() - 2);
    let share = position - float(stop);
    let channel = |channel: usize| {
        let (low, high) = (STOPS[stop][channel], STOPS[stop + 1][channel]);
        level8((high - low).mul_add(share, low))
    };

    Color32::from_rgb(channel(0), channel(1), channel(2))
}
