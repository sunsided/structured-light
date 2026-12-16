//! An interactive 3D view of a reconstructed surface.
//!
//! The surface is drawn into a texture of its own, which egui shows like any other image. That
//! keeps depth buffer and antialiasing independent of how the window itself is drawn, and the
//! surface is redrawn only when something changes.

use eframe::{
    egui::{Color32, PointerButton, Pos2, Rect, Sense, TextureId, Ui, Vec2, pos2},
    egui_wgpu::RenderState,
    wgpu::{self, util::DeviceExt},
};
use nalgebra::{Isometry3, Matrix4, Perspective3, Point3, Rotation3, Vector3};

use crate::{export::Mesh, raster::dimension};

/// Colour format of the texture.
const COLOUR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Format of the depth buffer.
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Samples per pixel for smooth edges.
const SAMPLES: u32 = 4;
/// Vertical field of view in radians.
const FIELD_OF_VIEW: f32 = 0.6;
/// Bytes per vertex: position, normal and albedo.
const STRIDE: u64 = 28;

/// How the surface is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shading {
    /// Uniform matte material, which shows the shape best.
    Clay,
    /// The measured reflectance.
    Albedo,
    /// Surface direction as colour.
    Normals,
}

impl Shading {
    /// All options with their labels.
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Clay, "Clay"),
        (Self::Albedo, "Albedo"),
        (Self::Normals, "Normals"),
    ];

    /// The number by which the shader knows the option.
    fn code(self) -> f32 {
        match self {
            Self::Clay => 0.0,
            Self::Albedo => 1.0,
            Self::Normals => 2.0,
        }
    }
}

/// Position of the viewer relative to the surface.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Orbit {
    /// Rotation around the vertical axis in radians; 0 is the position of the webcam.
    yaw: f32,
    /// Elevation in radians.
    pitch: f32,
    /// Distance from the target, relative to the distance that shows the whole surface.
    zoom: f32,
    /// Point looked at, in millimetres from the centre of the surface.
    target: Vector3<f32>,
}

impl Default for Orbit {
    /// Slightly from the side, which reads as three-dimensional at once.
    fn default() -> Self {
        Self {
            yaw: 0.45,
            pitch: 0.15,
            zoom: 1.0,
            target: Vector3::zeros(),
        }
    }
}

impl Orbit {
    /// Orientation of the viewer.
    fn rotation(&self) -> Rotation3<f32> {
        Rotation3::from_axis_angle(&Vector3::y_axis(), self.yaw)
            * Rotation3::from_axis_angle(&Vector3::x_axis(), -self.pitch)
    }

    /// Turns by a pointer movement in points.
    fn turn(&mut self, delta: Vec2) {
        /// Radians per point.
        const SPEED: f32 = 0.008;
        /// Just short of looking straight down, where left and right become undefined.
        const STEEPEST: f32 = 1.5;

        self.yaw -= delta.x * SPEED;
        self.pitch = (self.pitch + delta.y * SPEED).clamp(-STEEPEST, STEEPEST);
    }

    /// Shifts the target so that the surface follows the pointer. `scale` is in millimetres per
    /// point.
    fn pan(&mut self, delta: Vec2, scale: f32) {
        self.target += self.rotation() * Vector3::new(-delta.x, delta.y, 0.0) * scale;
    }
}

/// A surface in graphics memory.
struct Model {
    /// Interleaved vertices.
    vertices: wgpu::Buffer,
    /// Three indices per triangle.
    indices: wgpu::Buffer,
    /// Number of indices.
    count: u32,
    /// Centre of the bounding box in millimetres.
    centre: Vector3<f32>,
    /// Half the diagonal of the bounding box in millimetres.
    radius: f32,
}

/// The textures drawn into.
struct Target {
    /// Size in pixels.
    size: [u32; 2],
    /// Antialiased colours.
    samples: wgpu::TextureView,
    /// Depth of each sample.
    depth: wgpu::TextureView,
    /// Final colours.
    colour: wgpu::TextureView,
    /// Name under which egui knows `colour`.
    id: TextureId,
}

/// The 3D view and its graphics resources.
pub struct MeshView {
    /// Access to the graphics device.
    gpu: RenderState,
    /// The compiled drawing program.
    pipeline: wgpu::RenderPipeline,
    /// Transformation, lights and shading.
    uniforms: wgpu::Buffer,
    /// Connects `uniforms` to the shader.
    binding: wgpu::BindGroup,
    /// The current surface.
    model: Option<Model>,
    /// Created when the view is first shown.
    target: Option<Target>,
    /// Position of the viewer.
    orbit: Orbit,
    /// How the surface is coloured.
    pub shading: Shading,
    /// What the texture currently shows, to avoid drawing it again.
    drawn: Option<(Orbit, Shading)>,
}

impl MeshView {
    /// Prepares the graphics device.
    #[must_use]
    pub fn new(gpu: RenderState) -> Self {
        let device = &gpu.device;
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh uniforms"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipeline = pipeline(device);
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });

        Self {
            gpu,
            pipeline,
            uniforms,
            binding,
            model: None,
            target: None,
            orbit: Orbit::default(),
            shading: Shading::Clay,
            drawn: None,
        }
    }

    /// Replaces the surface and returns to the initial view.
    pub fn load(&mut self, mesh: &Mesh) {
        self.model = Model::new(&self.gpu.device, mesh);
        self.reset();
        self.drawn = None;
    }

    /// Returns to the initial view.
    pub fn reset(&mut self) {
        self.orbit = Orbit::default();
    }

    /// Draws the view over the remaining space and handles turning, panning and zooming.
    pub fn show(&mut self, ui: &mut Ui) {
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let radius = self.model.as_ref().map_or(1.0, |model| model.radius);

        if response.double_clicked() {
            self.reset();
        }
        if response.dragged() {
            let is_panning = response.dragged_by(PointerButton::Secondary)
                || response.dragged_by(PointerButton::Middle)
                || ui.input(|input| input.modifiers.shift);
            if is_panning {
                let height = 2.0 * distance(radius, self.orbit.zoom) * (FIELD_OF_VIEW / 2.0).tan();
                self.orbit
                    .pan(response.drag_delta(), height / area.height().max(1.0));
            } else {
                self.orbit.turn(response.drag_delta());
            }
        }
        if response.hovered() {
            let factor = ui
                .input(|input| input.zoom_delta() * (input.smooth_scroll_delta().y / 300.0).exp());
            self.orbit.zoom = (self.orbit.zoom / factor).clamp(0.05, 5.0);
        }

        let scale = ui.ctx().pixels_per_point();
        self.render([pixels(area.width() * scale), pixels(area.height() * scale)]);
        if let Some(target) = &self.target {
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            ui.painter().image(target.id, area, whole, Color32::WHITE);
        }
    }

    /// Updates the texture if anything has changed since it was drawn.
    fn render(&mut self, size: [u32; 2]) {
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.size != size)
        {
            self.resize(size);
            self.drawn = None;
        }

        let wanted = Some((self.orbit, self.shading));
        if self.drawn == wanted {
            return;
        }
        self.drawn = wanted;

        if let (Some(target), Some(model)) = (&self.target, &self.model) {
            let uniforms = uniforms(&self.orbit, self.shading, model, size);
            self.gpu.queue.write_buffer(&self.uniforms, 0, &uniforms);
            self.draw(target, model);
        }
    }

    /// Records and submits the drawing commands.
    fn draw(&self, target: &Target, model: &Model) {
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mesh"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.samples,
                    resolve_target: Some(&target.colour),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.binding, &[]);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..model.count, 0, 0..1);
        }

        self.gpu.queue.submit([encoder.finish()]);
    }

    /// Creates textures of a new size and tells egui about them.
    fn resize(&mut self, size: [u32; 2]) {
        let device = &self.gpu.device;
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let visible = attachment | wgpu::TextureUsages::TEXTURE_BINDING;
        let colour = texture(device, size, COLOUR, 1, visible);

        let mut renderer = self.gpu.renderer.write();
        let filter = wgpu::FilterMode::Linear;
        let id = if let Some(target) = &self.target {
            renderer.update_egui_texture_from_wgpu_texture(device, &colour, filter, target.id);
            target.id
        } else {
            renderer.register_native_texture(device, &colour, filter)
        };
        drop(renderer);

        self.target = Some(Target {
            size,
            samples: texture(device, size, COLOUR, SAMPLES, attachment),
            depth: texture(device, size, DEPTH, SAMPLES, attachment),
            colour,
            id,
        });
    }
}

impl Model {
    /// Uploads a mesh, or returns `None` if it has no triangles.
    fn new(device: &wgpu::Device, mesh: &Mesh) -> Option<Self> {
        let first = Vector3::from(*mesh.positions.first()?);
        if mesh.triangles.is_empty() {
            return None;
        }

        let (low, high) = mesh
            .positions
            .iter()
            .map(|&position| Vector3::from(position))
            .fold((first, first), |(low, high), position| {
                (low.inf(&position), high.sup(&position))
            });
        let vertices: Vec<u8> = mesh
            .positions
            .iter()
            .zip(&mesh.normals)
            .zip(&mesh.albedo)
            .flat_map(|((position, normal), albedo)| position.iter().chain(normal).chain([albedo]))
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        let indices: Vec<u8> = mesh
            .triangles
            .iter()
            .flatten()
            .flat_map(|index| index.to_ne_bytes())
            .collect();

        Some(Self {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh vertices"),
                contents: &vertices,
                usage: wgpu::BufferUsages::VERTEX,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh indices"),
                contents: &indices,
                usage: wgpu::BufferUsages::INDEX,
            }),
            count: dimension(mesh.triangles.len() * 3),
            centre: (low + high) / 2.0,
            radius: ((high - low).norm() / 2.0).max(f32::EPSILON),
        })
    }
}

/// Distance from which a surface of the given radius fills the view at a zoom of 1.
fn distance(radius: f32, zoom: f32) -> f32 {
    zoom * radius / (FIELD_OF_VIEW / 2.0).sin()
}

/// Rounds a length to pixels, staying within what every graphics device supports.
fn pixels(length: f32) -> u32 {
    dimension(crate::num::index(f64::from(length.round())).clamp(1, 8192))
}

/// Size of the shader's uniform block in bytes: a matrix and three vectors.
const UNIFORM_SIZE: u64 = 28 * 4;

/// Fills the shader's uniform block.
fn uniforms(orbit: &Orbit, shading: Shading, model: &Model, size: [u32; 2]) -> Vec<u8> {
    let rotation = orbit.rotation();
    let distance = distance(model.radius, orbit.zoom);
    let target = model.centre + orbit.target;
    let eye = target + rotation * Vector3::z() * distance;
    let key = rotation * Vector3::new(-0.55, 0.65, 0.55).normalize();
    let fill = rotation * Vector3::new(0.85, 0.0, 0.5).normalize();

    let vector = |vector: Vector3<f32>, last: f32| [vector.x, vector.y, vector.z, last];
    transform(eye, target, distance, model.radius, size)
        .iter()
        .copied()
        .chain(vector(key, 0.0))
        .chain(vector(fill, 0.0))
        .chain(vector(eye, shading.code()))
        .flat_map(f32::to_ne_bytes)
        .collect()
}

/// Projection from millimetres to clip space.
fn transform(
    eye: Vector3<f32>,
    target: Vector3<f32>,
    distance: f32,
    radius: f32,
    [width, height]: [u32; 2],
) -> Matrix4<f32> {
    /// Maps the depth range of OpenGL, -1 to 1, to that of wgpu, 0 to 1.
    const DEPTH_RANGE: Matrix4<f32> = Matrix4::new(
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 0.5, 0.5, //
        0.0, 0.0, 0.0, 1.0,
    );

    let aspect = crate::num::single(f64::from(width) / f64::from(height));
    // In a narrow view, the width limits what fits.
    let field_of_view = 2.0 * ((FIELD_OF_VIEW / 2.0).tan() / aspect.min(1.0)).atan();
    let near = (distance - 4.0 * radius).max(distance * 0.02);
    let projection = Perspective3::new(aspect, field_of_view, near, distance + 4.0 * radius);
    let view = Isometry3::look_at_rh(&Point3::from(eye), &Point3::from(target), &Vector3::y());

    DEPTH_RANGE * projection.to_homogeneous() * view.to_homogeneous()
}

/// Creates a texture and returns its view.
fn texture(
    device: &wgpu::Device,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    sample_count: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh view"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// Compiles the drawing program.
fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::include_wgsl!("mesh.wgsl"));

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mesh"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32],
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fragment"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(COLOUR.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The target appears in the middle of the view at a valid depth, and up is up.
    #[test]
    fn target_is_centred() {
        let target = Vector3::new(10.0, -20.0, -450.0);
        let eye = target + Orbit::default().rotation() * Vector3::z() * 300.0;
        let transform = transform(eye, target, 300.0, 80.0, [1600, 900]);
        let project = |point: Vector3<f32>| transform.transform_point(&Point3::from(point));

        let centre = project(target);
        assert!(centre.x.abs() < 1e-3 && centre.y.abs() < 1e-3, "{centre}");
        assert!((0.0..1.0).contains(&centre.z), "{centre}");
        assert!(project(target + Vector3::y()).y > 0.0);
    }
}
