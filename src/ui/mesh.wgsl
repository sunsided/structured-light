// Studio lighting for a scanned surface. Lights and camera move together.

struct Scene {
    // From millimetres to clip space.
    transform: mat4x4<f32>,
    // Direction towards the main light.
    key: vec4<f32>,
    // Direction towards the weaker light from the other side.
    fill: vec4<f32>,
    // Position of the viewer; w selects clay (0), albedo (1) or normals (2).
    eye: vec4<f32>,
}

@group(0) @binding(0) var<uniform> scene: Scene;

struct Surface {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo: f32,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo: f32,
) -> Surface {
    return Surface(scene.transform * vec4(position, 1.0), position, normal, albedo);
}

@fragment
fn fragment(surface: Surface, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let normal = normalize(surface.normal);
    if scene.eye.w > 1.5 {
        return vec4(normal * 0.5 + 0.5, 1.0);
    }

    // The inside of the shell stays dark, so that it is not mistaken for the surface.
    if !front {
        return vec4(0.10, 0.11, 0.13, 1.0);
    }

    let view = normalize(scene.eye.xyz - surface.position);
    let key = max(dot(normal, scene.key.xyz), 0.0);
    let fill = max(dot(normal, scene.fill.xyz), 0.0);
    let gloss = pow(max(dot(normal, normalize(scene.key.xyz + view)), 0.0), 40.0);

    var base = vec3(0.60, 0.57, 0.53);
    var shine = 0.06;
    if scene.eye.w > 0.5 {
        base = vec3(surface.albedo);
        shine = 0.0;
    }

    let warm = vec3(1.00, 0.95, 0.88) * key * 0.95;
    let cool = vec3(0.55, 0.70, 0.90) * fill * 0.35;
    let light = base * (warm + cool + 0.05) + gloss * shine;

    return vec4(pow(light, vec3(1.0 / 2.2)), 1.0);
}
