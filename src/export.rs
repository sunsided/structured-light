//! Meshes and image maps for use in other programs.

use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

use crate::{
    error::{Error, Result},
    geometry::Vec3,
    num::{level8, single},
    photometric::Reconstruction,
    raster::dimension,
};

/// Depth step between neighbouring pixels, relative to the depth, above which the surface is torn
/// rather than bridged by a long sliver.
const TEAR: f32 = 0.02;

/// Triangle mesh with one vertex per object pixel.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    /// Vertex positions in millimetres with y up and z towards the viewer.
    pub positions: Vec<[f32; 3]>,
    /// Outward unit normals in the same frame.
    pub normals: Vec<[f32; 3]>,
    /// Reflectance from 0 to 1.
    pub albedo: Vec<f32>,
    /// Vertex indices, counter-clockwise seen from outside.
    pub triangles: Vec<[u32; 3]>,
}

/// Converts from the camera frame to the y-up frame most 3D programs use.
fn upright(vector: &Vec3) -> [f32; 3] {
    [single(vector.x), single(-vector.y), single(-vector.z)]
}

impl Mesh {
    /// Connects neighbouring surface points of a reconstruction.
    ///
    /// # Panics
    ///
    /// Panics above 2^32 vertices, which no supported camera reaches.
    #[must_use]
    pub fn new(surface: &Reconstruction) -> Self {
        let mut mesh = Self::default();
        let mut vertex = vec![None; surface.mask.len()];

        for (pixel, vertex) in vertex.iter_mut().enumerate() {
            if let Some(point) = surface.point(pixel) {
                *vertex = Some(dimension(mesh.positions.len()));
                mesh.positions.push(upright(&point));
                mesh.normals.push(upright(&surface.normals[pixel]));
                mesh.albedo.push(surface.albedo.data[pixel].clamp(0.0, 1.0));
            }
        }

        let width = surface.camera.width;
        for pixel in 0..surface.mask.len().saturating_sub(width) {
            if pixel % width + 1 < width {
                let corners = [pixel, pixel + width, pixel + width + 1, pixel + 1];
                mesh.add_quad(corners, &vertex, &surface.depth.data);
            }
        }

        mesh
    }

    /// Adds up to two triangles between four pixels given counter-clockwise.
    fn add_quad(&mut self, corners: [usize; 4], vertex: &[Option<u32>], depth: &[f32]) {
        let [a, b, c, d] = corners;

        for triangle in [[a, b, c], [a, c, d]] {
            let near = triangle
                .map(|pixel| depth[pixel])
                .into_iter()
                .fold(f32::MAX, f32::min);
            let far = triangle
                .map(|pixel| depth[pixel])
                .into_iter()
                .fold(0.0, f32::max);

            if let [Some(a), Some(b), Some(c)] = triangle.map(|pixel| vertex[pixel])
                && far - near < TEAR * near
            {
                self.triangles.push([a, b, c]);
            }
        }
    }

    /// Writes a binary PLY file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if the file cannot be written.
    pub fn save_ply(&self, path: &Path) -> Result<()> {
        write_file(path, |out| {
            write!(
                out,
                "ply\nformat binary_little_endian 1.0\ncomment units: millimetres\n\
                 element vertex {}\n\
                 property float x\nproperty float y\nproperty float z\n\
                 property float nx\nproperty float ny\nproperty float nz\n\
                 property uchar red\nproperty uchar green\nproperty uchar blue\n\
                 element face {}\nproperty list uchar uint vertex_indices\nend_header\n",
                self.positions.len(),
                self.triangles.len()
            )?;

            for ((position, normal), albedo) in
                self.positions.iter().zip(&self.normals).zip(&self.albedo)
            {
                for value in position.iter().chain(normal) {
                    out.write_all(&value.to_le_bytes())?;
                }
                out.write_all(&[level8(f64::from(*albedo) * 255.0); 3])?;
            }

            for triangle in &self.triangles {
                out.write_all(&[3])?;
                for vertex in triangle {
                    out.write_all(&vertex.to_le_bytes())?;
                }
            }

            Ok(())
        })
    }

    /// Writes a Wavefront OBJ file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if the file cannot be written.
    pub fn save_obj(&self, path: &Path) -> Result<()> {
        write_file(path, |out| {
            writeln!(out, "# units: millimetres")?;
            for [x, y, z] in &self.positions {
                writeln!(out, "v {x} {y} {z}")?;
            }
            for [x, y, z] in &self.normals {
                writeln!(out, "vn {x} {y} {z}")?;
            }
            for triangle in &self.triangles {
                let [a, b, c] = triangle.map(|vertex| vertex + 1);
                writeln!(out, "f {a}//{a} {b}//{b} {c}//{c}")?;
            }

            Ok(())
        })
    }
}

/// Creates a file and hands a buffered writer to `content`.
fn write_file(
    path: &Path,
    content: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
) -> Result<()> {
    let write = || {
        let mut out = BufWriter::new(File::create(path)?);
        content(&mut out)?;
        out.flush()
    };

    write().map_err(Error::io(path))
}

/// Colour conventionally used to display a normal: x right, y up and z towards the viewer map to
/// red, green and blue.
#[must_use]
pub fn normal_colour(normal: &Vec3) -> [u8; 3] {
    upright(normal).map(|value| level8(f64::from(value).mul_add(127.5, 127.5)))
}

/// Writes mesh and maps of a reconstruction into `folder`, creating it if needed.
///
/// The depth map stores hundredths of a millimetre, the albedo map reflectance up to 1.
///
/// # Errors
///
/// Returns [`Error::Io`] or [`Error::Image`] if a file cannot be written.
///
/// # Panics
///
/// Panics if the maps do not match the camera's resolution.
pub fn save(surface: &Reconstruction, folder: &Path) -> Result<()> {
    /// Depth that a white pixel stands for, so that one level is a hundredth of a millimetre.
    const DEPTH_SCALE: f64 = 655.35;

    fs::create_dir_all(folder).map_err(Error::io(folder))?;
    let mesh = Mesh::new(surface);
    mesh.save_ply(&folder.join("mesh.ply"))?;
    mesh.save_obj(&folder.join("mesh.obj"))?;
    surface
        .depth
        .save_png(&folder.join("depth.png"), DEPTH_SCALE)?;
    surface.albedo.save_png(&folder.join("albedo.png"), 1.0)?;

    let colours = surface
        .mask
        .iter()
        .zip(&surface.normals)
        .flat_map(|(&inside, normal)| {
            if inside {
                normal_colour(normal)
            } else {
                [0; 3]
            }
        })
        .collect();
    let path = folder.join("normals.png");
    let (width, height) = (surface.camera.width, surface.camera.height);
    image::RgbImage::from_raw(dimension(width), dimension(height), colours)
        .expect("the buffer holds three bytes per pixel")
        .save(&path)
        .map_err(Error::image(&path))
}
