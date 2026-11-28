use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use jiff::Timestamp;
use macroquad::camera::{Camera2D, Camera3D, Projection, set_camera, set_default_camera};
use macroquad::color::Color;
use macroquad::material::{gl_use_default_material, gl_use_material};
use macroquad::math::{Vec2, Vec3, vec2, vec3, vec4};
use macroquad::models::{Mesh, Vertex, draw_mesh};
use macroquad::shapes::draw_rectangle;
use macroquad::texture::{
    FilterMode, RenderTarget, RenderTargetParams, Texture2D, render_target_ex,
};
use macroquad::time::get_time;
use macroquad::window::{clear_background, screen_dpi_scale, screen_height, screen_width};
use time::OffsetDateTime;

use crate::daylight::DaylightWindow;
use crate::shaders3d::{MAT_EMISSIVE, MAT_MATTE, MAT_METAL, MAT_WATER, ShaderBank};
use crate::theme::palette;

pub const FLIP_DURATION_SECONDS: f32 = 0.34;
pub const PANEL_FLIP_DURATION_SECONDS: f32 = 0.58;
pub const MAX_PANEL_TEXTURE_DIM: u32 = 2048;

const SOLAR_ARC_HALF_SPAN_X: f32 = 3.2;
const SOLAR_ARC_PEAK_Y: f32 = 1.7;
const SOLAR_ARC_BASE_Z: f32 = -1.2;
const SOLAR_ARC_CURVE_Z: f32 = 0.4;
const SOLAR_ARC_SAMPLES: usize = 25;
const GOLDEN_HOUR_FRACTION: f32 = 0.10;
const MAX_LOWER_SHADOW_ALPHA: f32 = 0.55;
const DIORAMA_Z_SHIFT: f32 = 1.0;
const DIORAMA_PEDESTAL_BASE_RX: f32 = 3.8;
const DIORAMA_PEDESTAL_RZ: f32 = 2.15;
const DIORAMA_PLINTH_BASE_RX: f32 = 3.94;
const DIORAMA_PLINTH_RZ: f32 = 2.26;
const CLOUD_SHADOW_RADIUS: f32 = 0.52;
const PRISM_SIDES: usize = 6;
const DIORAMA_NIGHT_STAR_COUNT: usize = 12;

fn clamp_logical_rect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    screen_w: f32,
    screen_h: f32,
) -> Option<(f32, f32, f32, f32)> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || !screen_w.is_finite()
        || !screen_h.is_finite()
    {
        return None;
    }
    if width <= 0.0 || height <= 0.0 || screen_w <= 0.0 || screen_h <= 0.0 {
        return None;
    }

    let left = x.clamp(0.0, screen_w);
    let right = (x + width).clamp(0.0, screen_w);
    let top = y.clamp(0.0, screen_h);
    let bottom = (y + height).clamp(0.0, screen_h);
    let clamped_w = right - left;
    let clamped_h = bottom - top;

    if clamped_w <= 0.0 || clamped_h <= 0.0 {
        return None;
    }

    Some((left, top, clamped_w, clamped_h))
}

pub fn viewport_rect_to_gl(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    screen_h: f32,
    dpi_scale: f32,
) -> Option<(i32, i32, i32, i32)> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || !screen_h.is_finite()
        || !dpi_scale.is_finite()
    {
        return None;
    }
    if width <= 0.0 || height <= 0.0 || screen_h <= 0.0 || dpi_scale <= 0.0 {
        return None;
    }

    let left = x.max(0.0);
    let right = (x + width).max(0.0);
    let clamped_w = right - left;

    let top = y.clamp(0.0, screen_h);
    let bottom = (y + height).clamp(0.0, screen_h);
    let clamped_h = bottom - top;

    if clamped_w <= 0.0 || clamped_h <= 0.0 {
        return None;
    }

    let vx = (left * dpi_scale).round() as i32;
    let vy = ((screen_h - bottom) * dpi_scale).round().max(0.0) as i32;
    let vw = (clamped_w * dpi_scale).round() as i32;
    let vh = (clamped_h * dpi_scale).round() as i32;

    if vw <= 0 || vh <= 0 {
        return None;
    }

    Some((vx, vy, vw, vh))
}

fn vertex_with_normal(
    position: Vec3,
    uv: Vec2,
    color: Color,
    normal: Vec3,
    material: f32,
) -> Vertex {
    let n = normal.normalize_or_zero();
    Vertex {
        position,
        uv,
        color: color.into(),
        normal: vec4(n.x, n.y, n.z, material),
    }
}

struct MeshBuilder {
    vertices: Vec<Vertex>,
    indices: Vec<u16>,
}

impl MeshBuilder {
    fn with_capacity(vertices: usize, indices: usize) -> Self {
        Self {
            vertices: Vec::with_capacity(vertices.min(usize::from(u16::MAX))),
            indices: Vec::with_capacity(indices),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_triangle_with_normals(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        n0: Vec3,
        n1: Vec3,
        n2: Vec3,
        material: f32,
        color: Color,
    ) {
        if self.vertices.len() + 3 > usize::from(u16::MAX) {
            return;
        }
        let base = self.vertices.len() as u16;
        self.vertices
            .push(vertex_with_normal(p0, vec2(0.0, 0.0), color, n0, material));
        self.vertices
            .push(vertex_with_normal(p1, vec2(1.0, 0.0), color, n1, material));
        self.vertices
            .push(vertex_with_normal(p2, vec2(0.5, 1.0), color, n2, material));
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad_with_normals(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        p3: Vec3,
        n0: Vec3,
        n1: Vec3,
        n2: Vec3,
        n3: Vec3,
        material: f32,
        color: Color,
    ) {
        if self.vertices.len() + 4 > usize::from(u16::MAX) {
            return;
        }
        let base = self.vertices.len() as u16;
        self.vertices
            .push(vertex_with_normal(p0, vec2(0.0, 0.0), color, n0, material));
        self.vertices
            .push(vertex_with_normal(p1, vec2(1.0, 0.0), color, n1, material));
        self.vertices
            .push(vertex_with_normal(p2, vec2(1.0, 1.0), color, n2, material));
        self.vertices
            .push(vertex_with_normal(p3, vec2(0.0, 1.0), color, n3, material));
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn build(self) -> Mesh {
        Mesh {
            vertices: self.vertices,
            indices: self.indices,
            texture: None,
        }
    }
}

fn empty_mesh() -> Mesh {
    Mesh {
        vertices: Vec::new(),
        indices: Vec::new(),
        texture: None,
    }
}

fn rotate_vec3_x(v: Vec3, angle_rad: f32) -> Vec3 {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    vec3(v.x, v.y * cos_a - v.z * sin_a, v.y * sin_a + v.z * cos_a)
}

fn rotate_vec3_y(v: Vec3, angle_rad: f32) -> Vec3 {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    vec3(v.x * cos_a + v.z * sin_a, v.y, -v.x * sin_a + v.z * cos_a)
}

fn blend_color(a: Color, b: Color, t: f32) -> Color {
    let k = t.clamp(0.0, 1.0);
    Color::new(
        a.r + (b.r - a.r) * k,
        a.g + (b.g - a.g) * k,
        a.b + (b.b - a.b) * k,
        a.a + (b.a - a.a) * k,
    )
}

fn shade_color(base: Color, factor: f32) -> Color {
    Color::new(
        (base.r * factor).clamp(0.0, 1.0),
        (base.g * factor).clamp(0.0, 1.0),
        (base.b * factor).clamp(0.0, 1.0),
        base.a,
    )
}

pub fn shade_triangle_color(
    base: Color,
    normal: Vec3,
    light_dir: Vec3,
    view_dir: Vec3,
    ambient: f32,
    spec_strength: f32,
) -> Color {
    let n = normal.normalize_or_zero();
    let l = light_dir.normalize_or_zero();
    let v = view_dir.normalize_or_zero();

    let ndotl = n.dot(l);
    let diffuse = ndotl.max(0.0);
    let ambient_clamped = ambient.clamp(0.0, 1.0);
    let hemisphere = ambient_clamped * (0.65 + 0.35 * (ndotl * 0.5 + 0.5));
    let lighting = hemisphere + (1.0 - ambient_clamped) * diffuse;

    let spec = if diffuse > 0.0 && spec_strength > 0.0 {
        let half_vec = (l + v).normalize_or_zero();
        half_vec.dot(n).max(0.0).powf(20.0) * spec_strength
    } else {
        0.0
    };

    Color::new(
        (base.r * lighting + spec).clamp(0.0, 1.0),
        (base.g * lighting + spec).clamp(0.0, 1.0),
        (base.b * lighting + spec).clamp(0.0, 1.0),
        base.a,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_lit_box_mesh_styled(
    origin: Vec3,
    half_extents: Vec3,
    rotation_x: f32,
    pivot_offset: Vec3,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    ambient: f32,
    spec_strength: f32,
    material: f32,
    gpu_shaded: bool,
) -> Mesh {
    let hx = half_extents.x.abs();
    let hy = half_extents.y.abs();
    let hz = half_extents.z.abs();

    let faces: [([Vec3; 4], Vec3); 6] = [
        (
            [
                vec3(-hx, -hy, hz),
                vec3(hx, -hy, hz),
                vec3(hx, hy, hz),
                vec3(-hx, hy, hz),
            ],
            Vec3::Z,
        ),
        (
            [
                vec3(hx, -hy, -hz),
                vec3(-hx, -hy, -hz),
                vec3(-hx, hy, -hz),
                vec3(hx, hy, -hz),
            ],
            -Vec3::Z,
        ),
        (
            [
                vec3(-hx, hy, hz),
                vec3(hx, hy, hz),
                vec3(hx, hy, -hz),
                vec3(-hx, hy, -hz),
            ],
            Vec3::Y,
        ),
        (
            [
                vec3(-hx, -hy, -hz),
                vec3(hx, -hy, -hz),
                vec3(hx, -hy, hz),
                vec3(-hx, -hy, hz),
            ],
            -Vec3::Y,
        ),
        (
            [
                vec3(hx, -hy, hz),
                vec3(hx, -hy, -hz),
                vec3(hx, hy, -hz),
                vec3(hx, hy, hz),
            ],
            Vec3::X,
        ),
        (
            [
                vec3(-hx, -hy, -hz),
                vec3(-hx, -hy, hz),
                vec3(-hx, hy, hz),
                vec3(-hx, hy, -hz),
            ],
            -Vec3::X,
        ),
    ];

    let mut builder = MeshBuilder::with_capacity(24, 36);
    for (corners, local_normal) in faces {
        let world_normal = rotate_vec3_x(local_normal, rotation_x).normalize_or_zero();
        let color = if gpu_shaded {
            base_color
        } else {
            shade_triangle_color(
                base_color,
                world_normal,
                light_dir,
                view_dir,
                ambient,
                spec_strength,
            )
        };
        let p0 = origin + rotate_vec3_x(pivot_offset + corners[0], rotation_x);
        let p1 = origin + rotate_vec3_x(pivot_offset + corners[1], rotation_x);
        let p2 = origin + rotate_vec3_x(pivot_offset + corners[2], rotation_x);
        let p3 = origin + rotate_vec3_x(pivot_offset + corners[3], rotation_x);
        builder.push_quad_with_normals(
            p0,
            p1,
            p2,
            p3,
            world_normal,
            world_normal,
            world_normal,
            world_normal,
            material,
            color,
        );
    }
    builder.build()
}

pub fn build_lit_box_mesh(
    center: Vec3,
    half_extents: Vec3,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
) -> Mesh {
    build_lit_box_mesh_styled(
        center,
        half_extents,
        0.0,
        Vec3::ZERO,
        base_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_MATTE,
        false,
    )
}

pub fn build_lit_transformed_box_mesh(
    origin: Vec3,
    half_extents: Vec3,
    rotation_x: f32,
    pivot_offset: Vec3,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
) -> Mesh {
    build_lit_box_mesh_styled(
        origin,
        half_extents,
        rotation_x,
        pivot_offset,
        base_color,
        light_dir,
        view_dir,
        0.24,
        0.36,
        MAT_MATTE,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_lit_icosphere_mesh_with_material(
    center: Vec3,
    radius: f32,
    subdivisions: u8,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    emissive: f32,
    material: f32,
    gpu_shaded: bool,
) -> Mesh {
    if !radius.is_finite() || radius <= 0.0 {
        return empty_mesh();
    }

    let phi = (1.0 + 5.0_f32.sqrt()) * 0.5;
    let base_verts: [Vec3; 12] = [
        vec3(-1.0, phi, 0.0).normalize(),
        vec3(1.0, phi, 0.0).normalize(),
        vec3(-1.0, -phi, 0.0).normalize(),
        vec3(1.0, -phi, 0.0).normalize(),
        vec3(0.0, -1.0, phi).normalize(),
        vec3(0.0, 1.0, phi).normalize(),
        vec3(0.0, -1.0, -phi).normalize(),
        vec3(0.0, 1.0, -phi).normalize(),
        vec3(phi, 0.0, -1.0).normalize(),
        vec3(phi, 0.0, 1.0).normalize(),
        vec3(-phi, 0.0, -1.0).normalize(),
        vec3(-phi, 0.0, 1.0).normalize(),
    ];

    let base_faces: [[usize; 3]; 20] = [
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];

    let mut triangles: Vec<[Vec3; 3]> = base_faces
        .iter()
        .map(|f| [base_verts[f[0]], base_verts[f[1]], base_verts[f[2]]])
        .collect();

    for _ in 0..subdivisions.min(3) {
        let mut next = Vec::with_capacity(triangles.len() * 4);
        for [a, b, c] in triangles {
            let ab = (a + b).normalize();
            let bc = (b + c).normalize();
            let ca = (c + a).normalize();
            next.push([a, ab, ca]);
            next.push([b, bc, ab]);
            next.push([c, ca, bc]);
            next.push([ab, bc, ca]);
        }
        triangles = next;
    }

    let e = emissive.clamp(0.0, 1.0);
    let ambient = (0.24 + e * 0.44).clamp(0.0, 0.76);
    let mut builder = MeshBuilder::with_capacity(triangles.len() * 3, triangles.len() * 3);

    for [a, mut b, mut c] in triangles {
        let mut normal = (b - a).cross(c - a).normalize_or_zero();
        if normal.dot(a + b + c) < 0.0 {
            std::mem::swap(&mut b, &mut c);
            normal = -normal;
        }
        let color = if gpu_shaded {
            base_color
        } else {
            let lit = shade_triangle_color(base_color, normal, light_dir, view_dir, ambient, 0.38);
            Color::new(
                (lit.r + base_color.r * e * 0.20).clamp(0.0, 1.0),
                (lit.g + base_color.g * e * 0.20).clamp(0.0, 1.0),
                (lit.b + base_color.b * e * 0.20).clamp(0.0, 1.0),
                base_color.a,
            )
        };
        builder.push_triangle_with_normals(
            center + a * radius,
            center + b * radius,
            center + c * radius,
            a,
            b,
            c,
            material,
            color,
        );
    }

    builder.build()
}

pub fn build_lit_icosphere_mesh(
    center: Vec3,
    radius: f32,
    subdivisions: u8,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    emissive: f32,
) -> Mesh {
    let material = if emissive >= 0.4 {
        MAT_EMISSIVE
    } else {
        MAT_MATTE
    };
    build_lit_icosphere_mesh_with_material(
        center,
        radius,
        subdivisions,
        base_color,
        light_dir,
        view_dir,
        emissive,
        material,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_lit_prism_segment_mesh_with_material(
    start: Vec3,
    end: Vec3,
    radius: f32,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    material: f32,
    gpu_shaded: bool,
) -> Mesh {
    let delta = end - start;
    if !radius.is_finite() || radius <= 0.0 || delta.length_squared() <= 1e-10 {
        return empty_mesh();
    }

    let axis = delta.normalize();
    let ref_up = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let right = axis.cross(ref_up).normalize();
    let forward = right.cross(axis).normalize();

    let mut ring_offsets = [Vec3::ZERO; PRISM_SIDES];
    for (idx, slot) in ring_offsets.iter_mut().enumerate() {
        let angle = (idx as f32 / PRISM_SIDES as f32) * TAU;
        let (sin_a, cos_a) = angle.sin_cos();
        *slot = (right * cos_a + forward * sin_a) * radius;
    }

    let mut builder = MeshBuilder::with_capacity(PRISM_SIDES * 10, PRISM_SIDES * 12);
    let start_cap_color = if gpu_shaded {
        base_color
    } else {
        shade_triangle_color(base_color, -axis, light_dir, view_dir, 0.24, 0.28)
    };
    let end_cap_color = if gpu_shaded {
        base_color
    } else {
        shade_triangle_color(base_color, axis, light_dir, view_dir, 0.24, 0.28)
    };

    for i in 0..PRISM_SIDES {
        let next = (i + 1) % PRISM_SIDES;
        let o0 = ring_offsets[i];
        let o1 = ring_offsets[next];
        let n0 = o0.normalize_or_zero();
        let n1 = o1.normalize_or_zero();
        let s0 = start + o0;
        let s1 = start + o1;
        let e0 = end + o0;
        let e1 = end + o1;

        let outward = (o0 + o1).normalize_or_zero();
        let side_color = if gpu_shaded {
            base_color
        } else {
            shade_triangle_color(base_color, outward, light_dir, view_dir, 0.24, 0.34)
        };

        let face_n = (s1 - s0).cross(e1 - s0);
        if face_n.dot(outward) >= 0.0 {
            builder.push_quad_with_normals(s0, s1, e1, e0, n0, n1, n1, n0, material, side_color);
        } else {
            builder.push_quad_with_normals(s0, e0, e1, s1, n0, n0, n1, n1, material, side_color);
        }

        let start_n = (s1 - start).cross(s0 - start);
        if start_n.dot(-axis) >= 0.0 {
            builder.push_triangle_with_normals(
                start,
                s1,
                s0,
                -axis,
                -axis,
                -axis,
                material,
                start_cap_color,
            );
        } else {
            builder.push_triangle_with_normals(
                start,
                s0,
                s1,
                -axis,
                -axis,
                -axis,
                material,
                start_cap_color,
            );
        }

        let end_n = (e0 - end).cross(e1 - end);
        if end_n.dot(axis) >= 0.0 {
            builder.push_triangle_with_normals(
                end,
                e0,
                e1,
                axis,
                axis,
                axis,
                material,
                end_cap_color,
            );
        } else {
            builder.push_triangle_with_normals(
                end,
                e1,
                e0,
                axis,
                axis,
                axis,
                material,
                end_cap_color,
            );
        }
    }

    builder.build()
}

pub fn build_lit_prism_segment_mesh(
    start: Vec3,
    end: Vec3,
    radius: f32,
    base_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
) -> Mesh {
    build_lit_prism_segment_mesh_with_material(
        start, end, radius, base_color, light_dir, view_dir, MAT_MATTE, false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_lit_elliptical_cylinder_mesh_with_material(
    center: Vec3,
    radius_x: f32,
    radius_z: f32,
    height: f32,
    segments: usize,
    top_color: Color,
    side_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    top_material: f32,
    side_material: f32,
    gpu_shaded: bool,
) -> Mesh {
    if !radius_x.is_finite()
        || !radius_z.is_finite()
        || !height.is_finite()
        || radius_x <= 0.0
        || radius_z <= 0.0
        || height <= 0.0
    {
        return empty_mesh();
    }

    let sides = segments.max(3);
    let half_h = height * 0.5;
    let y_top = center.y + half_h;
    let y_bot = center.y - half_h;
    let top_center = vec3(center.x, y_top, center.z);
    let bot_center = vec3(center.x, y_bot, center.z);

    let shaded_top = if gpu_shaded {
        top_color
    } else {
        shade_triangle_color(top_color, Vec3::Y, light_dir, view_dir, 0.28, 0.22)
    };
    let shaded_bot = if gpu_shaded {
        side_color
    } else {
        shade_triangle_color(side_color, -Vec3::Y, light_dir, view_dir, 0.22, 0.10)
    };

    let mut builder = MeshBuilder::with_capacity(sides * 10, sides * 12);

    for i in 0..sides {
        let a0 = (i as f32 / sides as f32) * TAU;
        let a1 = ((i + 1) as f32 / sides as f32) * TAU;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();

        let t0 = vec3(center.x + radius_x * c0, y_top, center.z + radius_z * s0);
        let t1 = vec3(center.x + radius_x * c1, y_top, center.z + radius_z * s1);
        let b0 = vec3(center.x + radius_x * c0, y_bot, center.z + radius_z * s0);
        let b1 = vec3(center.x + radius_x * c1, y_bot, center.z + radius_z * s1);

        let n0 = vec3(c0 / radius_x, 0.0, s0 / radius_z).normalize_or_zero();
        let n1 = vec3(c1 / radius_x, 0.0, s1 / radius_z).normalize_or_zero();
        let mid_angle = (a0 + a1) * 0.5;
        let outward =
            vec3(mid_angle.cos() / radius_x, 0.0, mid_angle.sin() / radius_z).normalize_or_zero();
        let shaded_side = if gpu_shaded {
            side_color
        } else {
            shade_triangle_color(side_color, outward, light_dir, view_dir, 0.22, 0.30)
        };

        builder.push_triangle_with_normals(
            top_center,
            t1,
            t0,
            Vec3::Y,
            Vec3::Y,
            Vec3::Y,
            top_material,
            shaded_top,
        );
        builder.push_triangle_with_normals(
            bot_center,
            b0,
            b1,
            -Vec3::Y,
            -Vec3::Y,
            -Vec3::Y,
            side_material,
            shaded_bot,
        );
        builder.push_quad_with_normals(b0, t0, t1, b1, n0, n0, n1, n1, side_material, shaded_side);
    }

    builder.build()
}

#[allow(clippy::too_many_arguments)]
pub fn build_lit_cylinder_mesh(
    center: Vec3,
    radius: f32,
    height: f32,
    segments: usize,
    top_color: Color,
    side_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
) -> Mesh {
    build_lit_elliptical_cylinder_mesh_with_material(
        center, radius, radius, height, segments, top_color, side_color, light_dir, view_dir,
        MAT_MATTE, MAT_MATTE, false,
    )
}

struct ArchipelagoHill {
    center: Vec3,
    radius_x: f32,
    radius_z: f32,
    x_stretch: f32,
    height: f32,
    peak_offset_x: f32,
    peak_offset_z: f32,
    sides: usize,
    rotation_y: f32,
    color: Color,
}

fn hill_base_ring(hill: &ArchipelagoHill) -> Vec<Vec3> {
    let side_count = hill.sides.max(4);
    let mut ring = Vec::with_capacity(side_count);

    for i in 0..side_count {
        let angle = (i as f32 / side_count as f32) * TAU;
        let jitter = 0.88 + 0.22 * ((i as f32 * 2.3 + hill.rotation_y).sin());
        let local = vec3(
            angle.cos() * hill.radius_x * jitter,
            0.0,
            angle.sin() * hill.radius_z * jitter,
        );
        let rotated = rotate_vec3_y(local, hill.rotation_y);
        ring.push(hill.center + vec3(rotated.x * hill.x_stretch, 0.0, rotated.z));
    }

    ring
}

fn build_lit_faceted_hill_mesh(
    hill: &ArchipelagoHill,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) -> Mesh {
    let ring = hill_base_ring(hill);
    let side_count = ring.len();
    let apex = hill.center
        + vec3(
            hill.peak_offset_x * hill.x_stretch,
            hill.height,
            hill.peak_offset_z,
        );

    let mut builder = MeshBuilder::with_capacity(side_count * 3, side_count * 3);
    for i in 0..side_count {
        let p0 = ring[i];
        let p1 = ring[(i + 1) % side_count];
        let mut normal = (p1 - apex).cross(p0 - apex).normalize_or_zero();
        let face_center = (p0 + p1 + apex) / 3.0;
        let flipped = normal.dot(face_center - hill.center) < 0.0;
        if flipped {
            normal = -normal;
        }
        let color = if gpu_shaded {
            hill.color
        } else {
            shade_triangle_color(hill.color, normal, light_dir, view_dir, 0.24, 0.18)
        };
        if flipped {
            builder
                .push_triangle_with_normals(apex, p0, p1, normal, normal, normal, MAT_MATTE, color);
        } else {
            builder
                .push_triangle_with_normals(apex, p1, p0, normal, normal, normal, MAT_MATTE, color);
        }
    }

    builder.build()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitFlapSlot {
    pub current: char,
    pub previous: char,
    pub progress: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitFlapBoard {
    slots: Vec<SplitFlapSlot>,
}

impl SplitFlapBoard {
    pub fn new(initial: &str) -> Self {
        let slots = initial
            .chars()
            .map(|ch| SplitFlapSlot {
                current: ch,
                previous: ch,
                progress: 1.0,
            })
            .collect();
        Self { slots }
    }

    pub fn update(&mut self, text: &str, dt_seconds: f32) {
        let dt = if dt_seconds.is_finite() {
            dt_seconds.max(0.0)
        } else {
            0.0
        };
        let step = dt / FLIP_DURATION_SECONDS;
        let target_chars: Vec<char> = text.chars().collect();
        let shared_len = self.slots.len().min(target_chars.len());

        for (slot, &target_ch) in self.slots[..shared_len]
            .iter_mut()
            .zip(&target_chars[..shared_len])
        {
            if target_ch != slot.current {
                slot.previous = slot.current;
                slot.current = target_ch;
                slot.progress = 0.0;
            } else if slot.progress < 1.0 {
                slot.progress = (slot.progress + step).min(1.0);
            }
        }

        if target_chars.len() < self.slots.len() {
            self.slots.truncate(target_chars.len());
        } else if target_chars.len() > self.slots.len() {
            for &ch in &target_chars[shared_len..] {
                self.slots.push(SplitFlapSlot {
                    current: ch,
                    previous: ch,
                    progress: 1.0,
                });
            }
        }
    }

    pub fn slots(&self) -> &[SplitFlapSlot] {
        &self.slots
    }

    pub fn is_animating(&self) -> bool {
        self.slots.iter().any(|slot| slot.progress < 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlapPose {
    pub angle_rad: f32,
    pub is_upper_falling: bool,
    pub lower_shadow_alpha: f32,
}

fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn compute_flap_pose(slot: &SplitFlapSlot) -> FlapPose {
    let clamped = if slot.progress.is_finite() {
        slot.progress.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let eased = ease_in_out_cubic(clamped);
    let angle_rad = eased * PI;
    let is_upper_falling = eased < 0.5;

    let lower_shadow_alpha = if clamped <= 0.0 || clamped >= 1.0 {
        0.0
    } else {
        MAX_LOWER_SHADOW_ALPHA * angle_rad.sin().max(0.0)
    };

    FlapPose {
        angle_rad,
        is_upper_falling,
        lower_shadow_alpha,
    }
}

pub fn digit_segments(ch: char) -> [bool; 7] {
    match ch {
        '0' => [true, true, true, false, true, true, true],
        '1' => [false, false, true, false, false, true, false],
        '2' => [true, false, true, true, true, false, true],
        '3' => [true, false, true, true, false, true, true],
        '4' => [false, true, true, true, false, true, false],
        '5' => [true, true, false, true, false, true, true],
        '6' => [true, true, false, true, true, true, true],
        '7' => [true, false, true, false, false, true, false],
        '8' => [true, true, true, true, true, true, true],
        '9' => [true, true, true, true, false, true, true],
        '-' => [false, false, false, true, false, false, false],
        _ => [false; 7],
    }
}

pub fn digit_half_segment_boxes(
    ch: char,
    upper: bool,
    half_w: f32,
    half_h: f32,
) -> Vec<(Vec3, Vec3)> {
    let seg_w = half_w * 0.68;
    let bar_t = (half_w * 0.16).min(half_h * 0.11).max(0.012);
    let bar_depth = (half_w * 0.042).clamp(0.0055, 0.0075);
    let top_y = half_h * 0.72;
    let gap_y = (half_h * 0.065).max(0.014);
    let mid_half_h = bar_t * 0.72;
    let vert_top = top_y - bar_t * 0.25;
    let vert_bot = gap_y + bar_t * 0.15;
    let vert_center_y = (vert_top + vert_bot) * 0.5;
    let vert_half_h = ((vert_top - vert_bot) * 0.5).max(0.01);

    if ch == ':' {
        let dot_y = if upper { half_h * 0.40 } else { -half_h * 0.40 };
        let dot_r = bar_t * 1.25;
        return vec![(vec3(0.0, dot_y, 0.0), vec3(dot_r, dot_r, bar_depth * 1.15))];
    }

    let segs = digit_segments(ch);
    let mut boxes = Vec::with_capacity(4);

    if upper {
        if segs[0] {
            boxes.push((vec3(0.0, top_y, 0.0), vec3(seg_w, bar_t, bar_depth)));
        }
        if segs[1] {
            boxes.push((
                vec3(-seg_w + bar_t, vert_center_y, 0.0),
                vec3(bar_t, vert_half_h, bar_depth),
            ));
        }
        if segs[2] {
            boxes.push((
                vec3(seg_w - bar_t, vert_center_y, 0.0),
                vec3(bar_t, vert_half_h, bar_depth),
            ));
        }
        if segs[3] {
            boxes.push((
                vec3(0.0, gap_y + mid_half_h, 0.0),
                vec3(seg_w - bar_t * 0.35, mid_half_h, bar_depth),
            ));
        }
    } else {
        if segs[3] {
            boxes.push((
                vec3(0.0, -(gap_y + mid_half_h), 0.0),
                vec3(seg_w - bar_t * 0.35, mid_half_h, bar_depth),
            ));
        }
        if segs[4] {
            boxes.push((
                vec3(-seg_w + bar_t, -vert_center_y, 0.0),
                vec3(bar_t, vert_half_h, bar_depth),
            ));
        }
        if segs[5] {
            boxes.push((
                vec3(seg_w - bar_t, -vert_center_y, 0.0),
                vec3(bar_t, vert_half_h, bar_depth),
            ));
        }
        if segs[6] {
            boxes.push((vec3(0.0, -top_y, 0.0), vec3(seg_w, bar_t, bar_depth)));
        }
    }

    boxes
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitFlapLayout {
    pub slot_pitch_x: f32,
    pub tile_half_w: f32,
    pub tile_half_h: f32,
    pub start_x: f32,
    pub wall_t: f32,
}

pub fn split_flap_layout(rect_w: f32, rect_h: f32, slot_count: usize) -> SplitFlapLayout {
    let safe_w = if rect_w.is_finite() {
        rect_w.max(1.0)
    } else {
        1.0
    };
    let safe_h = if rect_h.is_finite() {
        rect_h.max(1.0)
    } else {
        1.0
    };
    let aspect = (safe_w / safe_h).max(0.1);
    let visible_half_h = 0.68;
    let visible_half_w = visible_half_h * aspect;
    let tile_half_h = 0.42;
    let count = slot_count.max(1) as f32;
    let slot_pitch_x = (2.0 * visible_half_w * 0.75) / count;
    let tile_half_w = (slot_pitch_x * 0.41).min(tile_half_h * 0.76);
    let start_x = -((count - 1.0) * 0.5) * slot_pitch_x;
    let wall_t = (tile_half_w * 0.13).clamp(0.022, 0.044);

    SplitFlapLayout {
        slot_pitch_x,
        tile_half_w,
        tile_half_h,
        start_x,
        wall_t,
    }
}

pub fn split_flap_camera(rect_w: f32, rect_h: f32, orbit_time_s: f32) -> Camera3D {
    let safe_w = if rect_w.is_finite() {
        rect_w.max(1.0)
    } else {
        1.0
    };
    let safe_h = if rect_h.is_finite() {
        rect_h.max(1.0)
    } else {
        1.0
    };
    let aspect = (safe_w / safe_h).max(0.1);
    let fovy = 30.0_f32.to_radians();
    let visible_half_h = 0.68;
    let cam_z = visible_half_h / (fovy * 0.5).tan();
    let visible_half_w = visible_half_h * aspect;
    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let sway_x = (safe_time * 0.45).sin() * (visible_half_w * 0.08).clamp(0.12, 0.24);

    Camera3D {
        position: vec3(sway_x, 0.44, cam_z),
        target: vec3(0.0, -0.02, 0.0),
        up: Vec3::Y,
        fovy,
        aspect: Some(aspect),
        projection: Projection::Perspective,
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_static_digit_half_3d(
    cx: f32,
    card_front_z: f32,
    ch: char,
    upper: bool,
    half_w: f32,
    half_h: f32,
    color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    for (seg_offset, seg_half) in digit_half_segment_boxes(ch, upper, half_w, half_h) {
        let center = vec3(cx + seg_offset.x, seg_offset.y, card_front_z + seg_half.z);
        let mesh = build_lit_box_mesh_styled(
            center,
            seg_half,
            0.0,
            Vec3::ZERO,
            color,
            light_dir,
            view_dir,
            0.62,
            0.42,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&mesh);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tile_mechanical_3d(
    cx: f32,
    layout: &SplitFlapLayout,
    slot: &SplitFlapSlot,
    pose: &FlapPose,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let half_w = layout.tile_half_w;
    let half_h = layout.tile_half_h;
    let wall_t = layout.wall_t;
    let is_animating = slot.progress < 1.0;
    let outer_w = half_w + wall_t;
    let outer_h = half_h + wall_t;
    let split_gap = 0.015;

    let casing_color = Color::new(0.16, 0.21, 0.30, 1.0);
    let rim_color = Color::new(0.24, 0.31, 0.42, 1.0);
    let card_upper_color = Color::new(0.11, 0.15, 0.22, 1.0);
    let card_lower_color = Color::new(0.095, 0.13, 0.195, 1.0);
    let hinge_axle_color = Color::new(0.08, 0.10, 0.14, 1.0);
    let hinge_pin_color = Color::new(0.62, 0.69, 0.80, 1.0);
    let digit_color = Color::new(0.96, 0.98, 1.0, 1.0);
    let colon_color = Color::new(0.98, 0.76, 0.36, 1.0);

    let active_glyph_color = |ch: char| {
        if ch == ':' { colon_color } else { digit_color }
    };

    let back_housing = build_lit_box_mesh_styled(
        vec3(cx, 0.0, -0.12),
        vec3(outer_w, outer_h, 0.11),
        0.0,
        Vec3::ZERO,
        casing_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&back_housing);

    let rim_z_center = 0.016;
    let rim_half_z = 0.036;
    let top_rim = build_lit_box_mesh_styled(
        vec3(cx, half_h + wall_t * 0.5, rim_z_center),
        vec3(outer_w, wall_t * 0.5, rim_half_z),
        0.0,
        Vec3::ZERO,
        rim_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    let bottom_rim = build_lit_box_mesh_styled(
        vec3(cx, -(half_h + wall_t * 0.5), rim_z_center),
        vec3(outer_w, wall_t * 0.5, rim_half_z),
        0.0,
        Vec3::ZERO,
        rim_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    let left_rim = build_lit_box_mesh_styled(
        vec3(cx - (half_w + wall_t * 0.5), 0.0, rim_z_center),
        vec3(wall_t * 0.5, half_h, rim_half_z),
        0.0,
        Vec3::ZERO,
        rim_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    let right_rim = build_lit_box_mesh_styled(
        vec3(cx + (half_w + wall_t * 0.5), 0.0, rim_z_center),
        vec3(wall_t * 0.5, half_h, rim_half_z),
        0.0,
        Vec3::ZERO,
        rim_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&top_rim);
    draw_mesh(&bottom_rim);
    draw_mesh(&left_rim);
    draw_mesh(&right_rim);

    let card_half_h = (half_h - split_gap) * 0.5;
    let card_center_y = split_gap + card_half_h;
    let static_card_z = -0.009;
    let static_card_half_z = 0.005;
    let static_front_z = static_card_z + static_card_half_z;

    let upper_card = build_lit_box_mesh_styled(
        vec3(cx, card_center_y, static_card_z),
        vec3(half_w * 0.96, card_half_h, static_card_half_z),
        0.0,
        Vec3::ZERO,
        card_upper_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_MATTE,
        gpu_shaded,
    );
    draw_mesh(&upper_card);
    draw_static_digit_half_3d(
        cx,
        static_front_z,
        slot.current,
        true,
        half_w,
        half_h,
        active_glyph_color(slot.current),
        light_dir,
        view_dir,
        gpu_shaded,
    );

    let lower_shade = if is_animating {
        (1.0 - pose.lower_shadow_alpha).clamp(0.30, 1.0)
    } else {
        1.0
    };
    let lower_ch = if is_animating {
        slot.previous
    } else {
        slot.current
    };
    let lower_card = build_lit_box_mesh_styled(
        vec3(cx, -card_center_y, static_card_z),
        vec3(half_w * 0.96, card_half_h, static_card_half_z),
        0.0,
        Vec3::ZERO,
        shade_color(card_lower_color, lower_shade),
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_MATTE,
        gpu_shaded,
    );
    draw_mesh(&lower_card);
    draw_static_digit_half_3d(
        cx,
        static_front_z,
        lower_ch,
        false,
        half_w,
        half_h,
        shade_color(active_glyph_color(lower_ch), lower_shade),
        light_dir,
        view_dir,
        gpu_shaded,
    );

    let hinge_z = 0.018;
    let hinge_axle = build_lit_box_mesh_styled(
        vec3(cx, 0.0, hinge_z),
        vec3(half_w * 0.98, split_gap * 0.85, 0.012),
        0.0,
        Vec3::ZERO,
        hinge_axle_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&hinge_axle);

    let pin_half_w = (half_w * 0.08).clamp(0.016, 0.032);
    let pin_half_h = split_gap * 1.45;
    let left_pin = build_lit_box_mesh_styled(
        vec3(cx - half_w + pin_half_w, 0.0, hinge_z + 0.006),
        vec3(pin_half_w, pin_half_h, 0.018),
        0.0,
        Vec3::ZERO,
        hinge_pin_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    let right_pin = build_lit_box_mesh_styled(
        vec3(cx + half_w - pin_half_w, 0.0, hinge_z + 0.006),
        vec3(pin_half_w, pin_half_h, 0.018),
        0.0,
        Vec3::ZERO,
        hinge_pin_color,
        light_dir,
        view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&left_pin);
    draw_mesh(&right_pin);

    if is_animating {
        let flap_half_z = 0.0065;
        let flap_origin = vec3(cx, 0.0, hinge_z);
        let flap_base = if pose.is_upper_falling {
            card_upper_color
        } else {
            card_lower_color
        };
        let rotating_flap = build_lit_box_mesh_styled(
            flap_origin,
            vec3(half_w * 0.96, card_half_h, flap_half_z),
            pose.angle_rad,
            vec3(0.0, card_center_y, 0.0),
            flap_base,
            light_dir,
            view_dir,
            0.24,
            0.36,
            MAT_METAL,
            gpu_shaded,
        );
        draw_mesh(&rotating_flap);

        let front_color = active_glyph_color(slot.previous);
        for (seg_offset, seg_half) in digit_half_segment_boxes(slot.previous, true, half_w, half_h)
        {
            let bar = build_lit_box_mesh_styled(
                flap_origin,
                seg_half,
                pose.angle_rad,
                vec3(seg_offset.x, seg_offset.y, flap_half_z + seg_half.z),
                front_color,
                light_dir,
                view_dir,
                0.58,
                0.46,
                MAT_EMISSIVE,
                gpu_shaded,
            );
            draw_mesh(&bar);
        }

        let back_color = active_glyph_color(slot.current);
        for (seg_offset, seg_half) in digit_half_segment_boxes(slot.current, false, half_w, half_h)
        {
            let bar = build_lit_box_mesh_styled(
                flap_origin,
                seg_half,
                pose.angle_rad,
                vec3(seg_offset.x, -seg_offset.y, -(flap_half_z + seg_half.z)),
                back_color,
                light_dir,
                view_dir,
                0.58,
                0.46,
                MAT_EMISSIVE,
                gpu_shaded,
            );
            draw_mesh(&bar);
        }
    }
}

fn render_split_flap_clock_3d_shaded_at_time(
    shaders: &ShaderBank,
    board: &SplitFlapBoard,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    orbit_time_s: f32,
) {
    let screen_w = screen_width();
    let screen_h = screen_height();
    let Some((rect_x, rect_y, rect_w, rect_h)) =
        clamp_logical_rect(x, y, width, height, screen_w, screen_h)
    else {
        return;
    };
    let Some(viewport) =
        viewport_rect_to_gl(rect_x, rect_y, rect_w, rect_h, screen_h, screen_dpi_scale())
    else {
        return;
    };

    let slots = board.slots();
    if slots.is_empty() {
        return;
    }

    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let layout = split_flap_layout(rect_w, rect_h, slots.len());
    let mut camera = split_flap_camera(rect_w, rect_h, safe_time);
    camera.viewport = Some(viewport);

    let light_dir = vec3(-0.38, 0.78, 0.56).normalize();
    let poses: Vec<FlapPose> = slots.iter().map(compute_flap_pose).collect();
    let gpu_shaded = shaders.pbr_material().is_some();

    set_camera(&camera);
    if let Some(pbr) = shaders.pbr_material() {
        shaders.apply_pbr_uniforms(
            light_dir,
            camera.position,
            Color::new(1.0, 0.96, 0.90, 1.0),
            Color::new(0.42, 0.58, 0.82, 1.0),
            Color::new(0.08, 0.11, 0.18, 1.0),
            safe_time,
        );
        gl_use_material(pbr);
    }

    let rail_half_w =
        ((slots.len() as f32 - 1.0) * 0.5 * layout.slot_pitch_x) + layout.tile_half_w + 0.04;
    let rail_view_dir = (camera.position - vec3(0.0, 0.0, -0.25)).normalize_or_zero();
    let back_rail = build_lit_box_mesh_styled(
        vec3(0.0, 0.0, -0.25),
        vec3(rail_half_w, layout.tile_half_h * 0.78, 0.04),
        0.0,
        Vec3::ZERO,
        Color::new(0.09, 0.12, 0.18, 1.0),
        light_dir,
        rail_view_dir,
        0.24,
        0.30,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&back_rail);

    for (idx, (slot, pose)) in slots.iter().zip(&poses).enumerate() {
        let cx = layout.start_x + (idx as f32) * layout.slot_pitch_x;
        let view_dir = (camera.position - vec3(cx, 0.0, 0.0)).normalize_or_zero();
        draw_tile_mechanical_3d(cx, &layout, slot, pose, light_dir, view_dir, gpu_shaded);
    }

    if gpu_shaded {
        gl_use_default_material();
    }
    set_default_camera();
}

pub fn render_split_flap_clock_3d_shaded(
    shaders: &ShaderBank,
    board: &SplitFlapBoard,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    render_split_flap_clock_3d_shaded_at_time(
        shaders,
        board,
        x,
        y,
        width,
        height,
        get_time() as f32,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolarPhase {
    Night,
    CivilDawn,
    Day,
    GoldenHour,
    CivilDusk,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SolarSceneState {
    pub phase: SolarPhase,
    pub daylight_fraction: f32,
    pub sun_altitude_norm: f32,
    pub sun_position: [f32; 3],
    pub arc_points: Vec<[f32; 3]>,
    pub sun_color: Color,
    pub horizon_glow: Color,
    pub sky_tint: Color,
}

fn offset_datetime_to_jiff(now_utc: OffsetDateTime, fallback: Timestamp) -> Timestamp {
    let nanos = now_utc.unix_timestamp_nanos();
    let secs = nanos.div_euclid(1_000_000_000) as i64;
    let subsec = nanos.rem_euclid(1_000_000_000) as i32;
    Timestamp::new(secs, subsec).unwrap_or(fallback)
}

fn timestamp_seconds_f64(ts: Timestamp) -> f64 {
    ts.as_second() as f64 + f64::from(ts.subsec_nanosecond()) / 1e9
}

fn resolve_civil_boundary(
    civil_dt: jiff::civil::DateTime,
    anchor_civil: jiff::civil::DateTime,
    anchor_utc: Timestamp,
    time_zone: &str,
) -> Timestamp {
    if let Ok(zoned) = civil_dt.in_tz(time_zone) {
        return zoned.timestamp();
    }
    let duration = civil_dt.duration_since(anchor_civil);
    if let Ok(shifted) = anchor_utc.checked_add(duration) {
        return shifted;
    }
    anchor_utc
}

fn daytime_arc_point(t: f32) -> [f32; 3] {
    let theta = (t - 0.5) * PI;
    let x = SOLAR_ARC_HALF_SPAN_X * theta.sin();
    let elevation = theta.cos().max(0.0);
    let y = SOLAR_ARC_PEAK_Y * elevation;
    let z = SOLAR_ARC_BASE_Z + SOLAR_ARC_CURVE_Z * elevation;
    [x, y, z]
}

fn phase_palette(phase: SolarPhase) -> (Color, Color, Color) {
    match phase {
        SolarPhase::Night => (
            Color::new(0.36, 0.45, 0.62, 1.0),
            Color::new(0.11, 0.16, 0.26, 0.75),
            palette::INK,
        ),
        SolarPhase::CivilDawn => (
            Color::new(0.95, 0.56, 0.38, 1.0),
            Color::new(0.68, 0.36, 0.34, 0.85),
            Color::new(0.12, 0.15, 0.27, 1.0),
        ),
        SolarPhase::GoldenHour => (
            Color::new(0.98, 0.70, 0.28, 1.0),
            Color::new(palette::STALE.r, 0.55, 0.22, 0.90),
            Color::new(0.16, 0.18, 0.28, 1.0),
        ),
        SolarPhase::Day => (
            Color::new(1.0, 0.92, 0.66, 1.0),
            Color::new(0.38, 0.62, 0.84, 0.80),
            Color::new(0.12, 0.20, 0.33, 1.0),
        ),
        SolarPhase::CivilDusk => (
            Color::new(0.92, 0.42, 0.30, 1.0),
            Color::new(0.58, 0.28, 0.36, 0.85),
            Color::new(0.10, 0.12, 0.23, 1.0),
        ),
    }
}

pub fn compute_solar_scene(
    window: &DaylightWindow,
    now_utc: OffsetDateTime,
    time_zone: &str,
) -> SolarSceneState {
    let now_ts = offset_datetime_to_jiff(now_utc, window.sunrise_utc);
    let civil_dawn_ts = resolve_civil_boundary(
        window.civil_dawn,
        window.sunrise,
        window.sunrise_utc,
        time_zone,
    );
    let civil_dusk_ts = resolve_civil_boundary(
        window.civil_dusk,
        window.sunset,
        window.sunset_utc,
        time_zone,
    );

    let now_s = timestamp_seconds_f64(now_ts);
    let dawn_s = timestamp_seconds_f64(civil_dawn_ts);
    let sunrise_s = timestamp_seconds_f64(window.sunrise_utc);
    let sunset_s = timestamp_seconds_f64(window.sunset_utc);
    let dusk_s = timestamp_seconds_f64(civil_dusk_ts);

    let day_len = (sunset_s - sunrise_s).max(1.0);
    let daylight_fraction = ((now_s - sunrise_s) / day_len).clamp(0.0, 1.0) as f32;

    let phase = if now_s < dawn_s {
        SolarPhase::Night
    } else if now_s < sunrise_s {
        SolarPhase::CivilDawn
    } else if now_s <= sunset_s {
        if daylight_fraction <= GOLDEN_HOUR_FRACTION
            || daylight_fraction >= 1.0 - GOLDEN_HOUR_FRACTION
        {
            SolarPhase::GoldenHour
        } else {
            SolarPhase::Day
        }
    } else if now_s <= dusk_s {
        SolarPhase::CivilDusk
    } else {
        SolarPhase::Night
    };

    let (sun_altitude_norm, sun_position) = if now_s >= sunrise_s && now_s <= sunset_s {
        let theta = (daylight_fraction - 0.5) * PI;
        let altitude_norm = theta.cos().max(0.0);
        (altitude_norm, daytime_arc_point(daylight_fraction))
    } else if now_s >= dawn_s && now_s < sunrise_s {
        let twilight_len = (sunrise_s - dawn_s).max(1.0);
        let depth = ((sunrise_s - now_s) / twilight_len).clamp(0.0, 1.0) as f32;
        let altitude_norm = -0.22 * depth;
        (
            altitude_norm,
            [
                -SOLAR_ARC_HALF_SPAN_X,
                SOLAR_ARC_PEAK_Y * altitude_norm,
                SOLAR_ARC_BASE_Z,
            ],
        )
    } else if now_s > sunset_s && now_s <= dusk_s {
        let twilight_len = (dusk_s - sunset_s).max(1.0);
        let depth = ((now_s - sunset_s) / twilight_len).clamp(0.0, 1.0) as f32;
        let altitude_norm = -0.22 * depth;
        (
            altitude_norm,
            [
                SOLAR_ARC_HALF_SPAN_X,
                SOLAR_ARC_PEAK_Y * altitude_norm,
                SOLAR_ARC_BASE_Z,
            ],
        )
    } else if now_s < dawn_s {
        let night_depth = ((dawn_s - now_s) / 21_600.0).clamp(0.0, 1.0) as f32;
        let altitude_norm = -0.22 - 0.33 * night_depth;
        (
            altitude_norm,
            [
                -SOLAR_ARC_HALF_SPAN_X * (1.0 - night_depth),
                SOLAR_ARC_PEAK_Y * altitude_norm,
                SOLAR_ARC_BASE_Z - 0.25 * night_depth,
            ],
        )
    } else {
        let night_depth = ((now_s - dusk_s) / 21_600.0).clamp(0.0, 1.0) as f32;
        let altitude_norm = -0.22 - 0.33 * night_depth;
        (
            altitude_norm,
            [
                SOLAR_ARC_HALF_SPAN_X * (1.0 - night_depth),
                SOLAR_ARC_PEAK_Y * altitude_norm,
                SOLAR_ARC_BASE_Z - 0.25 * night_depth,
            ],
        )
    };

    let arc_points: Vec<[f32; 3]> = (0..SOLAR_ARC_SAMPLES)
        .map(|i| daytime_arc_point(i as f32 / (SOLAR_ARC_SAMPLES - 1) as f32))
        .collect();

    let (sun_color, horizon_glow, sky_tint) = phase_palette(phase);

    SolarSceneState {
        phase,
        daylight_fraction,
        sun_altitude_norm,
        sun_position,
        arc_points,
        sun_color,
        horizon_glow,
        sky_tint,
    }
}

pub fn solar_horizontal_scale(viewport_width: f32, viewport_height: f32) -> f32 {
    if !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return 1.0;
    }
    let aspect = (viewport_width / viewport_height).max(1.0);
    (aspect * 0.50).clamp(1.0, 10.0)
}

pub fn is_solar_arc_segment_lit(scene: &SolarSceneState, segment_fraction: f32) -> bool {
    scene.daylight_fraction > 0.0
        && matches!(scene.phase, SolarPhase::Day | SolarPhase::GoldenHour)
        && segment_fraction <= scene.daylight_fraction
}

pub fn diorama_cloud_count(precip_probability_pct: u8) -> usize {
    if precip_probability_pct < 10 {
        0
    } else if precip_probability_pct < 40 {
        2
    } else {
        3
    }
}

pub fn diorama_rain_streak_count(precip_probability_pct: u8) -> usize {
    if precip_probability_pct < 20 {
        0
    } else {
        let clamped = precip_probability_pct.min(100) as usize;
        4 + ((clamped - 20) * 14) / 80
    }
}

fn diorama_point_scaled(raw: [f32; 3], x_scale: f32) -> Vec3 {
    vec3(raw[0] * x_scale, raw[1], raw[2] + DIORAMA_Z_SHIFT)
}

pub fn compute_diorama_light_dir(scene: &SolarSceneState) -> Vec3 {
    let sun = diorama_point_scaled(scene.sun_position, 1.0);
    if scene.sun_altitude_norm > 0.05 {
        vec3(sun.x, sun.y.max(0.45), sun.z + 0.65).normalize()
    } else {
        match scene.phase {
            SolarPhase::CivilDawn => vec3(-0.72, 0.56, 0.40).normalize(),
            SolarPhase::CivilDusk => vec3(0.72, 0.56, 0.40).normalize(),
            _ => vec3(0.32, 0.80, 0.50).normalize(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DioramaOrbitController {
    azimuth_offset: f32,
    target_azimuth: f32,
    pitch_offset: f32,
    target_pitch: f32,
    dragging: bool,
    last_x: f32,
    last_y: f32,
}

impl Default for DioramaOrbitController {
    fn default() -> Self {
        Self::new()
    }
}

impl DioramaOrbitController {
    pub fn new() -> Self {
        Self {
            azimuth_offset: 0.0,
            target_azimuth: 0.0,
            pitch_offset: 0.0,
            target_pitch: 0.0,
            dragging: false,
            last_x: 0.0,
            last_y: 0.0,
        }
    }

    pub fn apply_pointer(&mut self, x: f32, y: f32, is_down: bool, in_diorama_rect: bool) {
        if !x.is_finite() || !y.is_finite() {
            if !is_down {
                self.dragging = false;
            }
            return;
        }

        if is_down {
            if !self.dragging {
                if in_diorama_rect {
                    self.dragging = true;
                    self.last_x = x;
                    self.last_y = y;
                }
            } else {
                let dx = x - self.last_x;
                let dy = y - self.last_y;
                self.last_x = x;
                self.last_y = y;
                self.target_azimuth = (self.target_azimuth + dx * 0.0065).clamp(-1.1, 1.1);
                self.target_pitch = (self.target_pitch + dy * 0.0045).clamp(-0.25, 0.35);
            }
        } else {
            self.dragging = false;
        }
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return;
        }
        let dt = dt_seconds.min(0.25);

        if !self.dragging {
            let relax = (-dt * 1.4).exp();
            self.target_azimuth *= relax;
            self.target_pitch *= relax;
            if self.target_azimuth.abs() < 1e-4 {
                self.target_azimuth = 0.0;
            }
            if self.target_pitch.abs() < 1e-4 {
                self.target_pitch = 0.0;
            }
        }

        let follow = 1.0 - (-dt * 12.0).exp();
        self.azimuth_offset += (self.target_azimuth - self.azimuth_offset) * follow;
        self.pitch_offset += (self.target_pitch - self.pitch_offset) * follow;

        if !self.dragging && self.target_azimuth == 0.0 && self.azimuth_offset.abs() < 1e-4 {
            self.azimuth_offset = 0.0;
        }
        if !self.dragging && self.target_pitch == 0.0 && self.pitch_offset.abs() < 1e-4 {
            self.pitch_offset = 0.0;
        }
    }

    pub fn azimuth_offset(&self) -> f32 {
        self.azimuth_offset
    }

    pub fn pitch_offset(&self) -> f32 {
        self.pitch_offset
    }
}

pub fn diorama_camera_with_orbit(
    rect_w: f32,
    rect_h: f32,
    orbit_time_s: f32,
    orbit_offset: (f32, f32),
) -> Camera3D {
    let safe_w = if rect_w.is_finite() {
        rect_w.max(1.0)
    } else {
        1.0
    };
    let safe_h = if rect_h.is_finite() {
        rect_h.max(1.0)
    } else {
        1.0
    };
    let aspect = (safe_w / safe_h).max(0.1);
    let x_scale = solar_horizontal_scale(safe_w, safe_h);
    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let safe_az = if orbit_offset.0.is_finite() {
        orbit_offset.0.clamp(-1.1, 1.1)
    } else {
        0.0
    };
    let safe_pitch = if orbit_offset.1.is_finite() {
        orbit_offset.1.clamp(-0.25, 0.35)
    } else {
        0.0
    };
    let max_azimuth = (0.22 / x_scale).clamp(0.035, 0.22);
    let azimuth = (safe_time * 0.25).sin() * max_azimuth + safe_az;
    let distance_scale = (1.85 / aspect).max(1.0);
    let distance = 8.8 * distance_scale;
    let base_elevation_y = 2.30 * distance_scale.sqrt();
    let target = vec3(0.0, 0.74, 0.0);
    let rel_y = base_elevation_y - target.y;
    let radius = (distance * distance + rel_y * rel_y).sqrt();
    let base_pitch = rel_y.atan2(distance);
    let pitch = (base_pitch + safe_pitch).clamp(0.06, 0.85);
    let horiz = radius * pitch.cos();
    let cam_pos = vec3(
        horiz * azimuth.sin(),
        target.y + radius * pitch.sin(),
        horiz * azimuth.cos(),
    );

    Camera3D {
        position: cam_pos,
        target,
        up: Vec3::Y,
        fovy: 31.0_f32.to_radians(),
        aspect: Some(aspect),
        projection: Projection::Perspective,
        ..Default::default()
    }
}

pub fn diorama_camera(rect_w: f32, rect_h: f32, orbit_time_s: f32) -> Camera3D {
    diorama_camera_with_orbit(rect_w, rect_h, orbit_time_s, (0.0, 0.0))
}

pub fn diorama_cloud_centers(
    precip_probability_pct: u8,
    x_scale: f32,
    orbit_time_s: f32,
) -> Vec<Vec3> {
    let cloud_count = diorama_cloud_count(precip_probability_pct);
    if cloud_count == 0 {
        return Vec::new();
    }

    let safe_scale = if x_scale.is_finite() {
        x_scale.max(1.0)
    } else {
        1.0
    };
    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let pedestal_rx = DIORAMA_PEDESTAL_BASE_RX * safe_scale;

    let cloud_specs: [(f32, f32, f32, f32); 3] = [
        (-1.45, 1.48, -1.18, 0.22),
        (1.15, 1.38, 1.28, 0.16),
        (-0.15, 1.66, -1.40, 0.26),
    ];

    cloud_specs
        .iter()
        .take(cloud_count)
        .map(|&(base_x, base_y, base_z, speed)| {
            let z_extreme = (base_z.abs() + CLOUD_SHADOW_RADIUS).min(DIORAMA_PEDESTAL_RZ * 0.99);
            let max_edge_x = pedestal_rx
                * (1.0 - (z_extreme / DIORAMA_PEDESTAL_RZ).powi(2))
                    .max(0.0)
                    .sqrt();
            let half_span = (max_edge_x - CLOUD_SHADOW_RADIUS - 0.05)
                .min(2.4 * safe_scale)
                .max(0.05);
            let span = half_span * 2.0;
            let drift = ((base_x * safe_scale + safe_time * speed * safe_scale + half_span)
                .rem_euclid(span))
                - half_span;
            let bob_y = base_y + (safe_time * 0.9 + base_z * 2.0).sin() * 0.04;
            vec3(drift, bob_y, base_z)
        })
        .collect()
}

fn archipelago_hills(x_scale: f32, hill_base: Color, ridge_base: Color) -> [ArchipelagoHill; 8] {
    let safe_scale = if x_scale.is_finite() {
        x_scale.max(1.0)
    } else {
        1.0
    };
    let x_stretch = (0.65 + 0.35 * safe_scale).min(2.6);

    [
        ArchipelagoHill {
            center: vec3(-1.35 * safe_scale, 0.0, -0.78),
            radius_x: 0.72,
            radius_z: 0.52,
            x_stretch,
            height: 0.68,
            peak_offset_x: 0.14,
            peak_offset_z: -0.06,
            sides: 6,
            rotation_y: 0.3,
            color: ridge_base,
        },
        ArchipelagoHill {
            center: vec3(0.15 * safe_scale, 0.0, -0.92),
            radius_x: 0.86,
            radius_z: 0.60,
            x_stretch,
            height: 0.82,
            peak_offset_x: -0.12,
            peak_offset_z: 0.08,
            sides: 6,
            rotation_y: 1.1,
            color: hill_base,
        },
        ArchipelagoHill {
            center: vec3(1.45 * safe_scale, 0.0, -0.75),
            radius_x: 0.72,
            radius_z: 0.52,
            x_stretch,
            height: 0.62,
            peak_offset_x: -0.10,
            peak_offset_z: -0.05,
            sides: 5,
            rotation_y: 2.0,
            color: ridge_base,
        },
        ArchipelagoHill {
            center: vec3(-2.05 * safe_scale, 0.0, 0.32),
            radius_x: 0.62,
            radius_z: 0.45,
            x_stretch,
            height: 0.42,
            peak_offset_x: 0.08,
            peak_offset_z: 0.04,
            sides: 5,
            rotation_y: 0.7,
            color: hill_base,
        },
        ArchipelagoHill {
            center: vec3(-0.65 * safe_scale, 0.0, 0.48),
            radius_x: 0.72,
            radius_z: 0.48,
            x_stretch,
            height: 0.48,
            peak_offset_x: -0.09,
            peak_offset_z: -0.04,
            sides: 6,
            rotation_y: 1.6,
            color: ridge_base,
        },
        ArchipelagoHill {
            center: vec3(0.95 * safe_scale, 0.0, 0.60),
            radius_x: 0.68,
            radius_z: 0.48,
            x_stretch,
            height: 0.44,
            peak_offset_x: 0.11,
            peak_offset_z: -0.04,
            sides: 5,
            rotation_y: 2.6,
            color: hill_base,
        },
        ArchipelagoHill {
            center: vec3(2.10 * safe_scale, 0.0, 0.38),
            radius_x: 0.58,
            radius_z: 0.44,
            x_stretch,
            height: 0.36,
            peak_offset_x: -0.06,
            peak_offset_z: 0.03,
            sides: 5,
            rotation_y: 0.4,
            color: ridge_base,
        },
        ArchipelagoHill {
            center: vec3(-0.10 * safe_scale, 0.0, 1.15),
            radius_x: 0.62,
            radius_z: 0.42,
            x_stretch,
            height: 0.30,
            peak_offset_x: 0.06,
            peak_offset_z: -0.03,
            sides: 5,
            rotation_y: 1.9,
            color: hill_base,
        },
    ]
}

pub fn diorama_hill_base_vertices(x_scale: f32) -> Vec<Vec3> {
    let neutral = Color::new(0.2, 0.25, 0.3, 1.0);
    archipelago_hills(x_scale, neutral, neutral)
        .iter()
        .flat_map(hill_base_ring)
        .collect()
}

pub fn diorama_spire_base(x_scale: f32) -> Vec3 {
    let safe_scale = if x_scale.is_finite() {
        x_scale.max(1.0)
    } else {
        1.0
    };
    let x_stretch = (0.65 + 0.35 * safe_scale).min(2.6);
    vec3(0.15 * safe_scale - 0.12 * x_stretch, 0.68, -0.84)
}

fn draw_diorama_archipelago_hills(
    scene: &SolarSceneState,
    x_scale: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let warm_blend = match scene.phase {
        SolarPhase::GoldenHour => 0.34,
        SolarPhase::Day => 0.18,
        SolarPhase::CivilDawn | SolarPhase::CivilDusk => 0.24,
        SolarPhase::Night => 0.0,
    };
    let hill_base = blend_color(
        Color::new(0.16, 0.24, 0.31, 1.0),
        scene.sun_color,
        warm_blend,
    );
    let ridge_base = blend_color(
        Color::new(0.20, 0.28, 0.36, 1.0),
        scene.horizon_glow,
        warm_blend * 0.85,
    );

    for hill in &archipelago_hills(x_scale, hill_base, ridge_base) {
        let mesh = build_lit_faceted_hill_mesh(hill, light_dir, view_dir, gpu_shaded);
        draw_mesh(&mesh);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_diorama_lighthouse_spire(
    scene: &SolarSceneState,
    x_scale: f32,
    orbit_time_s: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let base = diorama_spire_base(x_scale);
    let tower_top = Color::new(0.56, 0.64, 0.76, 1.0);
    let tower_side = Color::new(0.32, 0.39, 0.50, 1.0);
    let collar_color = Color::new(0.46, 0.54, 0.66, 1.0);

    let plinth = build_lit_elliptical_cylinder_mesh_with_material(
        base + vec3(0.0, 0.05, 0.0),
        0.11,
        0.11,
        0.10,
        10,
        collar_color,
        tower_side,
        light_dir,
        view_dir,
        MAT_METAL,
        MAT_METAL,
        gpu_shaded,
    );
    let shaft = build_lit_elliptical_cylinder_mesh_with_material(
        base + vec3(0.0, 0.26, 0.0),
        0.070,
        0.070,
        0.36,
        10,
        tower_top,
        tower_side,
        light_dir,
        view_dir,
        MAT_METAL,
        MAT_METAL,
        gpu_shaded,
    );
    let gallery = build_lit_elliptical_cylinder_mesh_with_material(
        base + vec3(0.0, 0.45, 0.0),
        0.10,
        0.10,
        0.055,
        10,
        tower_top,
        collar_color,
        light_dir,
        view_dir,
        MAT_METAL,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&plinth);
    draw_mesh(&shaft);
    draw_mesh(&gallery);

    let pulse = 0.80 + 0.20 * (orbit_time_s * 2.2).sin();
    let beacon_base = match scene.phase {
        SolarPhase::Night | SolarPhase::CivilDawn | SolarPhase::CivilDusk => {
            Color::new(1.0, 0.84, 0.42, 1.0)
        }
        SolarPhase::Day | SolarPhase::GoldenHour => Color::new(1.0, 0.78, 0.38, 1.0),
    };
    let beacon_color = shade_color(beacon_base, pulse);
    let beacon = build_lit_icosphere_mesh_with_material(
        base + vec3(0.0, 0.54, 0.0),
        0.068,
        1,
        beacon_color,
        light_dir,
        view_dir,
        0.72,
        MAT_EMISSIVE,
        gpu_shaded,
    );
    draw_mesh(&beacon);
}

fn draw_diorama_pylons_and_ribs(
    scene: &SolarSceneState,
    x_scale: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let pylon_side = Color::new(0.24, 0.30, 0.40, 1.0);
    let pylon_top = Color::new(0.42, 0.50, 0.62, 1.0);
    let east_beacon = Color::new(0.98, 0.72, 0.32, 1.0);
    let west_beacon = Color::new(0.94, 0.46, 0.32, 1.0);
    let rib_color = Color::new(0.26, 0.34, 0.46, 1.0);

    let east_base = scene
        .arc_points
        .first()
        .copied()
        .map(|p| diorama_point_scaled(p, x_scale))
        .unwrap_or_else(|| {
            vec3(
                -SOLAR_ARC_HALF_SPAN_X * x_scale,
                0.0,
                SOLAR_ARC_BASE_Z + DIORAMA_Z_SHIFT,
            )
        });
    let west_base = scene
        .arc_points
        .last()
        .copied()
        .map(|p| diorama_point_scaled(p, x_scale))
        .unwrap_or_else(|| {
            vec3(
                SOLAR_ARC_HALF_SPAN_X * x_scale,
                0.0,
                SOLAR_ARC_BASE_Z + DIORAMA_Z_SHIFT,
            )
        });

    for (pos, beacon_color) in [(east_base, east_beacon), (west_base, west_beacon)] {
        let pylon = build_lit_elliptical_cylinder_mesh_with_material(
            vec3(pos.x, 0.19, pos.z),
            0.12,
            0.12,
            0.38,
            8,
            pylon_top,
            pylon_side,
            light_dir,
            view_dir,
            MAT_METAL,
            MAT_METAL,
            gpu_shaded,
        );
        draw_mesh(&pylon);

        let beacon = build_lit_icosphere_mesh_with_material(
            vec3(pos.x, 0.44, pos.z),
            0.10,
            1,
            beacon_color,
            light_dir,
            view_dir,
            0.48,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&beacon);
    }

    let ew_rib = build_lit_prism_segment_mesh_with_material(
        vec3(east_base.x, 0.022, east_base.z),
        vec3(west_base.x, 0.022, west_base.z),
        0.028,
        blend_color(rib_color, scene.horizon_glow, 0.30),
        light_dir,
        view_dir,
        MAT_METAL,
        gpu_shaded,
    );
    let ns_rib = build_lit_prism_segment_mesh_with_material(
        vec3(0.0, 0.022, -DIORAMA_PEDESTAL_RZ * 0.92),
        vec3(0.0, 0.022, DIORAMA_PEDESTAL_RZ * 0.92),
        0.026,
        rib_color,
        light_dir,
        view_dir,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&ew_rib);
    draw_mesh(&ns_rib);
}

#[allow(clippy::too_many_arguments)]
fn draw_diorama_armillary_ring(
    center: Vec3,
    ring_radius: f32,
    tube_radius: f32,
    ring_segments: usize,
    tilt_x: f32,
    spin_y: f32,
    ring_color: Color,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let mut ring_points = Vec::with_capacity(ring_segments);
    for i in 0..ring_segments {
        let angle = (i as f32 / ring_segments as f32) * TAU;
        let local = vec3(angle.cos() * ring_radius, 0.0, angle.sin() * ring_radius);
        let tilted = rotate_vec3_x(local, tilt_x);
        let spun = rotate_vec3_y(tilted, spin_y);
        ring_points.push(center + spun);
    }

    for i in 0..ring_segments {
        let p0 = ring_points[i];
        let p1 = ring_points[(i + 1) % ring_segments];
        let seg = build_lit_prism_segment_mesh_with_material(
            p0,
            p1,
            tube_radius,
            ring_color,
            light_dir,
            view_dir,
            MAT_METAL,
            gpu_shaded,
        );
        draw_mesh(&seg);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_diorama_sun_and_armillary_opaque(
    scene: &SolarSceneState,
    sun_pos: Vec3,
    orbit_time_s: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let sun_key_dir = (vec3(0.35, 0.85, 0.65) + view_dir * 0.45).normalize();
    let sun_radius = if sun_pos.y >= 0.0 { 0.36 } else { 0.24 };
    let sun_mesh = build_lit_icosphere_mesh_with_material(
        sun_pos,
        sun_radius,
        2,
        scene.sun_color,
        sun_key_dir,
        view_dir,
        0.50,
        MAT_EMISSIVE,
        gpu_shaded,
    );
    draw_mesh(&sun_mesh);

    let outer_ring_color = blend_color(Color::new(0.95, 0.78, 0.40, 1.0), scene.sun_color, 0.45);
    let inner_ring_color = blend_color(Color::new(0.76, 0.84, 0.96, 1.0), scene.sun_color, 0.35);

    draw_diorama_armillary_ring(
        sun_pos,
        sun_radius * 1.56,
        0.028,
        16,
        0.50,
        orbit_time_s * 0.72,
        outer_ring_color,
        light_dir,
        view_dir,
        gpu_shaded,
    );
    draw_diorama_armillary_ring(
        sun_pos,
        sun_radius * 1.30,
        0.021,
        16,
        -0.62,
        -orbit_time_s * 1.04,
        inner_ring_color,
        light_dir,
        view_dir,
        gpu_shaded,
    );

    if sun_pos.y > 0.08 {
        let footprint = build_lit_elliptical_cylinder_mesh_with_material(
            vec3(sun_pos.x, 0.014, sun_pos.z),
            0.24,
            0.24,
            0.020,
            12,
            scene.sun_color,
            scene.horizon_glow,
            light_dir,
            view_dir,
            MAT_EMISSIVE,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&footprint);
    }
}

fn draw_diorama_clouds_opaque(clouds: &[Vec3], light_dir: Vec3, view_dir: Vec3, gpu_shaded: bool) {
    if clouds.is_empty() {
        return;
    }

    let cloud_color = Color::new(0.76, 0.83, 0.92, 1.0);
    let puff_offsets: [(Vec3, f32); 4] = [
        (vec3(0.0, 0.05, 0.0), 0.30),
        (vec3(-0.28, -0.02, 0.06), 0.23),
        (vec3(0.28, -0.01, -0.04), 0.24),
        (vec3(0.06, 0.12, -0.14), 0.21),
    ];

    for &center in clouds {
        for &(offset, puff_r) in &puff_offsets {
            let puff = build_lit_icosphere_mesh_with_material(
                center + offset,
                puff_r,
                1,
                cloud_color,
                light_dir,
                view_dir,
                0.08,
                MAT_MATTE,
                gpu_shaded,
            );
            draw_mesh(&puff);
        }
    }
}

pub fn build_diorama_cloud_shadow_mesh(center: Vec3) -> Mesh {
    let shadow_color = Color::new(0.03, 0.05, 0.10, 0.38);
    build_lit_elliptical_cylinder_mesh_with_material(
        vec3(center.x, 0.010, center.z),
        CLOUD_SHADOW_RADIUS,
        CLOUD_SHADOW_RADIUS,
        0.008,
        12,
        shadow_color,
        shadow_color,
        Vec3::Y,
        Vec3::Z,
        MAT_MATTE,
        MAT_MATTE,
        true,
    )
}

fn draw_diorama_cloud_shadows_flat(clouds: &[Vec3]) {
    for &center in clouds {
        let shadow = build_diorama_cloud_shadow_mesh(center);
        draw_mesh(&shadow);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_diorama_translucent_effects(
    scene: &SolarSceneState,
    sun_pos: Vec3,
    clouds: &[Vec3],
    precip_probability_pct: u8,
    orbit_time_s: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    if sun_pos.y > 0.08 {
        let sun_radius = 0.36;
        let pillar_top_y = (sun_pos.y - sun_radius * 0.92).max(0.05);
        let pillar_color = Color::new(
            scene.horizon_glow.r,
            scene.horizon_glow.g,
            scene.horizon_glow.b,
            0.72,
        );
        let pillar = build_lit_prism_segment_mesh_with_material(
            vec3(sun_pos.x, 0.02, sun_pos.z),
            vec3(sun_pos.x, pillar_top_y, sun_pos.z),
            0.032,
            pillar_color,
            light_dir,
            view_dir,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&pillar);
    }

    if clouds.is_empty() {
        return;
    }

    let rain_color = Color::new(0.45, 0.86, 1.0, 0.90);
    let rain_count = diorama_rain_streak_count(precip_probability_pct);
    for idx in 0..rain_count {
        let cloud = clouds[idx % clouds.len()];
        let slot = (idx / clouds.len()) as f32;
        let lane_x = ((slot * 0.37 + 0.19).fract() - 0.5) * 0.72;
        let lane_z = ((slot * 0.61 + 0.31).fract() - 0.5) * 0.42;
        let fall_t = (orbit_time_s * 1.45 + (idx as f32) * 0.23).rem_euclid(1.0);
        let top_y = (cloud.y - 0.22) * (1.0 - fall_t) + 0.28 * fall_t;
        let streak_len = 0.24;
        let start = vec3(cloud.x + lane_x, top_y, cloud.z + lane_z);
        let end = vec3(start.x + 0.05, (start.y - streak_len).max(0.03), start.z);
        let streak = build_lit_prism_segment_mesh_with_material(
            start,
            end,
            0.017,
            rain_color,
            light_dir,
            view_dir,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&streak);
    }
}

fn dashboard_sky_sun_uv(scene: &SolarSceneState) -> [f32; 2] {
    match scene.phase {
        SolarPhase::Day | SolarPhase::GoldenHour => {
            let u = 0.14 + 0.72 * scene.daylight_fraction.clamp(0.0, 1.0);
            let v = 0.68 - 0.50 * scene.sun_altitude_norm.clamp(0.0, 1.0);
            [u, v]
        }
        SolarPhase::CivilDawn => [0.16, 0.70],
        SolarPhase::CivilDusk => [0.84, 0.70],
        SolarPhase::Night => [0.18 + 0.64 * diorama_night_progress(scene), 0.24],
    }
}

pub fn render_dashboard_sky_backdrop_3d(
    shaders: &ShaderBank,
    scene: &SolarSceneState,
    precip_probability_pct: u8,
    orbit_time_s: f32,
    width: f32,
    height: f32,
) {
    let sun_uv = dashboard_sky_sun_uv(scene);
    let night_visibility = diorama_night_sky_visibility(scene.phase);
    let precip = f32::from(precip_probability_pct.min(100)) / 100.0;
    let horizon = Color::new(
        scene.horizon_glow.r,
        scene.horizon_glow.g,
        scene.horizon_glow.b,
        1.0,
    );
    shaders.draw_sky_backdrop(
        width,
        height,
        orbit_time_s,
        sun_uv,
        scene.sky_tint,
        horizon,
        scene.sun_color,
        night_visibility,
        precip,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn render_solar_diorama_3d_shaded(
    shaders: &ShaderBank,
    scene: &SolarSceneState,
    precip_probability_pct: u8,
    orbit_time_s: f32,
    orbit_offset: (f32, f32),
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let screen_w = screen_width();
    let screen_h = screen_height();
    let Some((rect_x, rect_y, rect_w, rect_h)) =
        clamp_logical_rect(x, y, width, height, screen_w, screen_h)
    else {
        return;
    };
    let Some(viewport) =
        viewport_rect_to_gl(rect_x, rect_y, rect_w, rect_h, screen_h, screen_dpi_scale())
    else {
        return;
    };

    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };

    if shaders.sky_material().is_some() {
        let horizon = Color::new(
            scene.horizon_glow.r,
            scene.horizon_glow.g,
            scene.horizon_glow.b,
            1.0,
        );
        shaders.draw_sky_backdrop_rect(
            rect_x,
            rect_y,
            rect_w,
            rect_h,
            safe_time,
            dashboard_sky_sun_uv(scene),
            scene.sky_tint,
            horizon,
            scene.sun_color,
            diorama_night_sky_visibility(scene.phase),
            f32::from(precip_probability_pct.min(100)) / 100.0,
        );
    } else {
        draw_rectangle(rect_x, rect_y, rect_w, rect_h, scene.sky_tint);
        let horizon_band_h = rect_h * 0.38;
        let horizon_band_color = Color::new(
            scene.horizon_glow.r,
            scene.horizon_glow.g,
            scene.horizon_glow.b,
            0.18,
        );
        draw_rectangle(
            rect_x,
            rect_y + rect_h - horizon_band_h,
            rect_w,
            horizon_band_h,
            horizon_band_color,
        );
    }

    let x_scale = solar_horizontal_scale(rect_w, rect_h);
    let mut camera = diorama_camera_with_orbit(rect_w, rect_h, safe_time, orbit_offset);
    camera.viewport = Some(viewport);

    let light_dir = compute_diorama_light_dir(scene);
    let view_dir = (camera.position - camera.target).normalize_or_zero();
    let gpu_shaded = shaders.pbr_material().is_some();

    set_camera(&camera);
    if let Some(pbr) = shaders.pbr_material() {
        let light_color = blend_color(scene.sun_color, Color::new(1.0, 0.98, 0.94, 1.0), 0.32);
        let sky_color = blend_color(scene.sky_tint, scene.horizon_glow, 0.48);
        shaders.apply_pbr_uniforms(
            light_dir,
            camera.position,
            light_color,
            sky_color,
            scene.sky_tint,
            safe_time,
        );
        gl_use_material(pbr);
    }

    let water_top = blend_color(
        Color::new(0.14, 0.24, 0.38, 1.0),
        scene.horizon_glow,
        match scene.phase {
            SolarPhase::GoldenHour => 0.24,
            SolarPhase::CivilDawn | SolarPhase::CivilDusk => 0.18,
            SolarPhase::Day => 0.14,
            SolarPhase::Night => 0.04,
        },
    );
    let rim_side = Color::new(0.11, 0.15, 0.23, 1.0);
    let pedestal = build_lit_elliptical_cylinder_mesh_with_material(
        vec3(0.0, -0.21, 0.0),
        DIORAMA_PEDESTAL_BASE_RX * x_scale,
        DIORAMA_PEDESTAL_RZ,
        0.42,
        36,
        water_top,
        rim_side,
        light_dir,
        view_dir,
        MAT_WATER,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&pedestal);

    let base_plinth = build_lit_elliptical_cylinder_mesh_with_material(
        vec3(0.0, -0.40, 0.0),
        DIORAMA_PLINTH_BASE_RX * x_scale,
        DIORAMA_PLINTH_RZ,
        0.12,
        36,
        Color::new(0.18, 0.24, 0.34, 1.0),
        Color::new(0.07, 0.10, 0.16, 1.0),
        light_dir,
        view_dir,
        MAT_METAL,
        MAT_METAL,
        gpu_shaded,
    );
    draw_mesh(&base_plinth);

    draw_diorama_archipelago_hills(scene, x_scale, light_dir, view_dir, gpu_shaded);
    draw_diorama_lighthouse_spire(scene, x_scale, safe_time, light_dir, view_dir, gpu_shaded);
    draw_diorama_pylons_and_ribs(scene, x_scale, light_dir, view_dir, gpu_shaded);

    let total_segments = scene.arc_points.len().saturating_sub(1).max(1) as f32;
    let lit_arc_color = blend_color(scene.horizon_glow, Color::new(1.0, 0.80, 0.34, 1.0), 0.45);
    let remaining_arc_color = Color::new(0.28, 0.38, 0.54, 1.0);

    for (idx, pair) in scene.arc_points.windows(2).enumerate() {
        let seg_fraction = (idx as f32 + 0.5) / total_segments;
        let is_lit = is_solar_arc_segment_lit(scene, seg_fraction);
        let seg_color = if is_lit {
            lit_arc_color
        } else {
            remaining_arc_color
        };
        let seg_mat = if is_lit { MAT_EMISSIVE } else { MAT_METAL };
        let seg = build_lit_prism_segment_mesh_with_material(
            diorama_point_scaled(pair[0], x_scale),
            diorama_point_scaled(pair[1], x_scale),
            0.055,
            seg_color,
            light_dir,
            view_dir,
            seg_mat,
            gpu_shaded,
        );
        draw_mesh(&seg);
    }

    let sun_pos = diorama_point_scaled(scene.sun_position, x_scale);
    let clouds = diorama_cloud_centers(precip_probability_pct, x_scale, safe_time);
    draw_diorama_night_sky_opaque(scene, x_scale, safe_time, view_dir, gpu_shaded);
    draw_diorama_sun_and_armillary_opaque(
        scene, sun_pos, safe_time, light_dir, view_dir, gpu_shaded,
    );
    draw_diorama_clouds_opaque(&clouds, light_dir, view_dir, gpu_shaded);
    draw_diorama_translucent_effects(
        scene,
        sun_pos,
        &clouds,
        precip_probability_pct,
        safe_time,
        light_dir,
        view_dir,
        gpu_shaded,
    );

    if gpu_shaded {
        gl_use_default_material();
    }
    draw_diorama_cloud_shadows_flat(&clouds);
    set_default_camera();
}

pub fn diorama_night_sky_visibility(phase: SolarPhase) -> f32 {
    match phase {
        SolarPhase::Night => 1.0,
        SolarPhase::CivilDawn | SolarPhase::CivilDusk => 0.45,
        SolarPhase::Day | SolarPhase::GoldenHour => 0.0,
    }
}

pub fn diorama_night_progress(scene: &SolarSceneState) -> f32 {
    match scene.phase {
        SolarPhase::CivilDusk => {
            let twilight_t = (-scene.sun_altitude_norm / 0.22).clamp(0.0, 1.0);
            0.08 * twilight_t
        }
        SolarPhase::Night => {
            let sun_x = if scene.sun_position[0].is_finite() {
                scene.sun_position[0]
            } else {
                0.0
            };
            let x_norm = (sun_x / SOLAR_ARC_HALF_SPAN_X).clamp(-1.0, 1.0);
            if x_norm >= 0.0 {
                0.08 + 0.42 * (1.0 - x_norm)
            } else {
                0.50 + 0.42 * (-x_norm)
            }
        }
        SolarPhase::CivilDawn => {
            let twilight_t = 1.0 - (-scene.sun_altitude_norm / 0.22).clamp(0.0, 1.0);
            0.92 + 0.08 * twilight_t
        }
        SolarPhase::Day | SolarPhase::GoldenHour => {
            if scene.daylight_fraction.is_finite() {
                scene.daylight_fraction.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
    }
}

pub fn diorama_moon_position(night_progress: f32, x_scale: f32) -> Vec3 {
    let safe_scale = if x_scale.is_finite() {
        x_scale.max(1.0)
    } else {
        1.0
    };
    let frac = if night_progress.is_finite() {
        night_progress.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let x = (frac - 0.5) * 4.4 * safe_scale;
    let arc = ((frac - 0.5) * PI).cos().max(0.0);
    let y = 1.64 + arc * 0.20;
    vec3(x, y, -1.15)
}

fn draw_diorama_night_sky_opaque(
    scene: &SolarSceneState,
    x_scale: f32,
    orbit_time_s: f32,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    let visibility = diorama_night_sky_visibility(scene.phase);
    if visibility <= 0.0 {
        return;
    }

    let star_light_dir = vec3(0.25, 0.85, 0.46).normalize();
    let star_peak_color = Color::new(0.86, 0.92, 1.0, 1.0);
    for i in 0..DIORAMA_NIGHT_STAR_COUNT {
        let idx_f = i as f32;
        let u = (idx_f + 0.5) / DIORAMA_NIGHT_STAR_COUNT as f32;
        let arc_norm = u * 2.0 - 1.0;
        let sx = arc_norm * 3.0 * x_scale;
        let sy = 1.50 + (1.0 - arc_norm * arc_norm) * 0.44 + (idx_f * 2.37).sin() * 0.14;
        let sz = -1.65 - (i % 3) as f32 * 0.20;
        let speed = 1.15 + (i % 4) as f32 * 0.35;
        let twinkle = 0.65 + 0.35 * (orbit_time_s * speed + idx_f * 1.9).sin();
        let intensity = ((0.30 + 0.70 * visibility) * twinkle).clamp(0.0, 1.0);
        let blended = blend_color(scene.sky_tint, star_peak_color, intensity);
        let star_color = Color::new(blended.r, blended.g, blended.b, 1.0);
        let radius = 0.036 + 0.014 * ((i % 3) as f32 * 0.5);
        let star_mesh = build_lit_icosphere_mesh_with_material(
            vec3(sx, sy, sz),
            radius,
            0,
            star_color,
            star_light_dir,
            view_dir,
            0.65 * visibility,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&star_mesh);
    }

    let moon_pos = diorama_moon_position(diorama_night_progress(scene), x_scale);
    let moon_light_dir = vec3(-0.62, 0.54, 0.56).normalize();
    let moon_blended = blend_color(
        scene.sky_tint,
        Color::new(0.76, 0.85, 0.98, 1.0),
        0.45 + 0.55 * visibility,
    );
    let moon_color = Color::new(moon_blended.r, moon_blended.g, moon_blended.b, 1.0);
    let moon_mesh = build_lit_icosphere_mesh_with_material(
        moon_pos,
        0.24,
        2,
        moon_color,
        moon_light_dir,
        view_dir,
        0.28 * visibility,
        MAT_MATTE,
        gpu_shaded,
    );
    draw_mesh(&moon_mesh);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeatherGlyphKind {
    ClearSun,
    PartlyCloudy,
    Rain,
    Snow,
}

pub fn classify_weather_glyph(temp_c: f64, precip_probability_pct: u8) -> WeatherGlyphKind {
    if precip_probability_pct < 15 {
        WeatherGlyphKind::ClearSun
    } else if precip_probability_pct < 35 {
        WeatherGlyphKind::PartlyCloudy
    } else if temp_c <= 0.5 {
        WeatherGlyphKind::Snow
    } else {
        WeatherGlyphKind::Rain
    }
}

pub fn weather_glyph_camera(rect_w: f32, rect_h: f32) -> Camera3D {
    let safe_w = if rect_w.is_finite() {
        rect_w.max(1.0)
    } else {
        1.0
    };
    let safe_h = if rect_h.is_finite() {
        rect_h.max(1.0)
    } else {
        1.0
    };
    let aspect = (safe_w / safe_h).max(0.1);
    let fovy = 32.0_f32.to_radians();
    let min_dim_scale = aspect.min(1.0);
    let distance = (1.22 / min_dim_scale) / (fovy * 0.5).tan() + 0.88;

    Camera3D {
        position: vec3(0.0, 0.42, distance),
        target: vec3(0.0, 0.0, 0.0),
        up: Vec3::Y,
        fovy,
        aspect: Some(aspect),
        projection: Projection::Perspective,
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_weather_cloud_cluster_3d(
    puffs: &[(Vec3, f32)],
    yaw: f32,
    bob_y: f32,
    color: Color,
    emissive: f32,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) {
    for &(offset, radius) in puffs {
        let pos = rotate_vec3_y(offset, yaw) + vec3(0.0, bob_y, 0.0);
        let mesh = build_lit_icosphere_mesh_with_material(
            pos, radius, 1, color, light_dir, view_dir, emissive, MAT_MATTE, gpu_shaded,
        );
        draw_mesh(&mesh);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_weather_glyph_3d_shaded(
    shaders: &ShaderBank,
    kind: WeatherGlyphKind,
    orbit_time_s: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let screen_w = screen_width();
    let screen_h = screen_height();
    let Some((rect_x, rect_y, rect_w, rect_h)) =
        clamp_logical_rect(x, y, width, height, screen_w, screen_h)
    else {
        return;
    };
    let Some(viewport) =
        viewport_rect_to_gl(rect_x, rect_y, rect_w, rect_h, screen_h, screen_dpi_scale())
    else {
        return;
    };

    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let mut camera = weather_glyph_camera(rect_w, rect_h);
    camera.viewport = Some(viewport);

    let light_dir = vec3(0.42, 0.80, 0.62).normalize();
    let view_dir = (camera.position - camera.target).normalize_or_zero();
    let bob_y = (safe_time * 1.4).sin() * 0.035;
    let gpu_shaded = shaders.pbr_material().is_some();

    set_camera(&camera);
    if let Some(pbr) = shaders.pbr_material() {
        shaders.apply_pbr_uniforms(
            light_dir,
            camera.position,
            Color::new(1.0, 0.96, 0.88, 1.0),
            Color::new(0.45, 0.64, 0.88, 1.0),
            Color::new(0.08, 0.12, 0.20, 1.0),
            safe_time,
        );
        gl_use_material(pbr);
    }

    match kind {
        WeatherGlyphKind::ClearSun => {
            let sun_color = Color::new(1.0, 0.82, 0.28, 1.0);
            let ring_color = Color::new(1.0, 0.68, 0.20, 1.0);
            let sun_center = vec3(0.0, bob_y, 0.0);
            let sun_mesh = build_lit_icosphere_mesh_with_material(
                sun_center,
                0.46,
                2,
                sun_color,
                light_dir,
                view_dir,
                0.45,
                MAT_EMISSIVE,
                gpu_shaded,
            );
            draw_mesh(&sun_mesh);

            draw_diorama_armillary_ring(
                sun_center,
                0.76,
                0.044,
                14,
                0.48,
                safe_time * 0.85,
                ring_color,
                light_dir,
                view_dir,
                gpu_shaded,
            );
        }
        WeatherGlyphKind::PartlyCloudy => {
            let yaw = (safe_time * 0.60).sin() * 0.28;
            let sun_pos = rotate_vec3_y(vec3(0.32, 0.26, -0.24), yaw) + vec3(0.0, bob_y * 0.6, 0.0);
            let sun_mesh = build_lit_icosphere_mesh_with_material(
                sun_pos,
                0.33,
                2,
                Color::new(1.0, 0.82, 0.30, 1.0),
                light_dir,
                view_dir,
                0.48,
                MAT_EMISSIVE,
                gpu_shaded,
            );
            draw_mesh(&sun_mesh);

            let puffs = [
                (vec3(-0.08, -0.06, 0.14), 0.33),
                (vec3(-0.42, -0.14, 0.18), 0.25),
                (vec3(0.28, -0.12, 0.16), 0.26),
            ];
            draw_weather_cloud_cluster_3d(
                &puffs,
                yaw,
                bob_y,
                Color::new(0.86, 0.91, 0.97, 1.0),
                0.12,
                light_dir,
                view_dir,
                gpu_shaded,
            );
        }
        WeatherGlyphKind::Rain => {
            let yaw = (safe_time * 0.55).sin() * 0.24;
            let puffs = [
                (vec3(0.0, 0.24, 0.0), 0.34),
                (vec3(-0.36, 0.14, 0.06), 0.26),
                (vec3(0.36, 0.16, -0.04), 0.26),
            ];
            draw_weather_cloud_cluster_3d(
                &puffs,
                yaw,
                bob_y * 0.5,
                Color::new(0.56, 0.66, 0.78, 1.0),
                0.06,
                light_dir,
                view_dir,
                gpu_shaded,
            );

            let rain_color = Color::new(0.36, 0.86, 1.0, 1.0);
            let lanes: [(f32, f32); 4] =
                [(-0.42, -0.06), (-0.14, 0.08), (0.14, -0.05), (0.42, 0.07)];
            for (idx, &(lx, lz)) in lanes.iter().enumerate() {
                let fall_t = (safe_time * 1.35 + idx as f32 * 0.27).rem_euclid(1.0);
                let top_y = -0.04 * (1.0 - fall_t) + (-0.56) * fall_t;
                let start = rotate_vec3_y(vec3(lx, top_y, lz), yaw);
                let end = rotate_vec3_y(vec3(lx - 0.08, top_y - 0.22, lz), yaw);
                let drop = build_lit_prism_segment_mesh_with_material(
                    start,
                    end,
                    0.036,
                    rain_color,
                    light_dir,
                    view_dir,
                    MAT_EMISSIVE,
                    gpu_shaded,
                );
                draw_mesh(&drop);
            }
        }
        WeatherGlyphKind::Snow => {
            let yaw = (safe_time * 0.50).sin() * 0.24;
            let puffs = [
                (vec3(0.0, 0.26, 0.0), 0.34),
                (vec3(-0.36, 0.16, 0.06), 0.26),
                (vec3(0.36, 0.18, -0.04), 0.26),
            ];
            draw_weather_cloud_cluster_3d(
                &puffs,
                yaw,
                bob_y * 0.5,
                Color::new(0.88, 0.94, 1.0, 1.0),
                0.18,
                light_dir,
                view_dir,
                gpu_shaded,
            );

            let crystal_color = Color::new(0.76, 0.93, 1.0, 1.0);
            let lanes: [(f32, f32); 4] =
                [(-0.42, -0.06), (-0.14, 0.08), (0.14, -0.05), (0.42, 0.07)];
            for (idx, &(lx, lz)) in lanes.iter().enumerate() {
                let idx_f = idx as f32;
                let fall_t = (safe_time * 0.65 + idx_f * 0.25).rem_euclid(1.0);
                let fy = -0.08 * (1.0 - fall_t) + (-0.72) * fall_t;
                let fx = lx + (safe_time * 1.4 + idx_f * 1.7).sin() * 0.07;
                let center = rotate_vec3_y(vec3(fx, fy, lz), yaw);
                let tumble = safe_time * 1.8 + idx_f * 1.1;

                let core = build_lit_box_mesh_styled(
                    center,
                    vec3(0.054, 0.054, 0.054),
                    tumble,
                    Vec3::ZERO,
                    crystal_color,
                    light_dir,
                    view_dir,
                    0.24,
                    0.36,
                    MAT_METAL,
                    gpu_shaded,
                );
                draw_mesh(&core);

                let spike_dir = rotate_vec3_y(rotate_vec3_x(vec3(0.0, 0.095, 0.0), tumble), yaw);
                let spike = build_lit_prism_segment_mesh_with_material(
                    center - spike_dir,
                    center + spike_dir,
                    0.022,
                    crystal_color,
                    light_dir,
                    view_dir,
                    MAT_METAL,
                    gpu_shaded,
                );
                draw_mesh(&spike);
            }
        }
    }

    if gpu_shaded {
        gl_use_default_material();
    }
    set_default_camera();
}

pub fn render_screensaver_backdrop_3d_shaded(
    shaders: &ShaderBank,
    orbit_time_s: f32,
    width: f32,
    height: f32,
) {
    let screen_w = screen_width();
    let screen_h = screen_height();
    let Some((rect_x, rect_y, rect_w, rect_h)) =
        clamp_logical_rect(0.0, 0.0, width, height, screen_w, screen_h)
    else {
        return;
    };
    let Some(viewport) =
        viewport_rect_to_gl(rect_x, rect_y, rect_w, rect_h, screen_h, screen_dpi_scale())
    else {
        return;
    };

    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };

    let zenith = Color::new(0.025, 0.04, 0.08, 1.0);
    let horizon = Color::new(0.07, 0.13, 0.23, 1.0);
    let lunar = Color::new(0.46, 0.64, 0.92, 1.0);
    if shaders.sky_material().is_some() {
        let glow_u = 0.5 + 0.22 * (safe_time * 0.04).sin();
        shaders.draw_sky_backdrop_rect(
            rect_x,
            rect_y,
            rect_w,
            rect_h,
            safe_time,
            [glow_u, 0.28],
            zenith,
            horizon,
            lunar,
            1.0,
            0.0,
        );
    } else {
        draw_rectangle(
            rect_x,
            rect_y,
            rect_w,
            rect_h,
            Color::new(0.03, 0.05, 0.09, 1.0),
        );
    }

    let aspect = (rect_w / rect_h).max(0.1);
    let cam_x = (safe_time * 0.08).sin() * 0.35;
    let cam_y = 0.55 + (safe_time * 0.06).cos() * 0.12;
    let camera = Camera3D {
        position: vec3(cam_x, cam_y, 9.0),
        target: vec3(0.0, 0.0, -4.0),
        up: Vec3::Y,
        fovy: 38.0_f32.to_radians(),
        aspect: Some(aspect),
        projection: Projection::Perspective,
        viewport: Some(viewport),
        ..Default::default()
    };

    let light_dir = vec3(0.20, 0.82, 0.54).normalize();
    let view_dir = (camera.position - camera.target).normalize_or_zero();
    let gpu_shaded = shaders.pbr_material().is_some();

    set_camera(&camera);
    if let Some(pbr) = shaders.pbr_material() {
        shaders.apply_pbr_uniforms(
            light_dir,
            camera.position,
            lunar,
            horizon,
            zenith,
            safe_time,
        );
        gl_use_material(pbr);
    }

    let star_count = 36_usize;
    let half_span_x = 10.5 * aspect.clamp(1.0, 2.4);
    let span_x = half_span_x * 2.0;
    for i in 0..star_count {
        let idx_f = i as f32;
        let layer = (i % 3) as f32;
        let z = -3.2 - layer * 4.2 - (idx_f * 1.37).sin().abs() * 1.8;
        let speed = 0.08 + (2.0 - layer) * 0.07;
        let base_x = ((idx_f * 0.618034).fract() * 2.0 - 1.0) * half_span_x;
        let x = (base_x + safe_time * speed + half_span_x).rem_euclid(span_x) - half_span_x;
        let y = ((idx_f * 0.414213).fract() * 2.0 - 1.0) * 5.2;
        let twinkle = 0.55 + 0.45 * (safe_time * (0.45 + layer * 0.25) + idx_f * 1.7).sin();
        let depth_dim = 1.0 - layer * 0.22;
        let brightness = twinkle * depth_dim;
        let color = Color::new(
            0.16 + 0.20 * brightness,
            0.24 + 0.26 * brightness,
            0.38 + 0.34 * brightness,
            1.0,
        );
        let radius = 0.042 + (2.0 - layer) * 0.014;
        let star = build_lit_icosphere_mesh_with_material(
            vec3(x, y, z),
            radius,
            0,
            color,
            light_dir,
            view_dir,
            0.35,
            MAT_EMISSIVE,
            gpu_shaded,
        );
        draw_mesh(&star);
    }

    let ring_segments = 28;
    let ring_rx = 8.4 * aspect.clamp(1.0, 2.2);
    let ring_rz = 3.8;
    let ring_spin = safe_time * 0.04;
    let rings: [(f32, f32, Color, f32); 2] = [
        (-2.35, 1.0, Color::new(0.14, 0.26, 0.42, 1.0), 0.055),
        (-2.68, 0.86, Color::new(0.09, 0.17, 0.30, 1.0), 0.040),
    ];

    for (ring_y, scale, ring_color, tube_r) in rings {
        let mut pts = Vec::with_capacity(ring_segments);
        for i in 0..ring_segments {
            let angle = (i as f32 / ring_segments as f32) * TAU + ring_spin;
            let local = vec3(
                angle.cos() * ring_rx * scale,
                0.0,
                angle.sin() * ring_rz * scale,
            );
            let tilted = rotate_vec3_x(local, 0.14);
            pts.push(vec3(tilted.x, ring_y + tilted.y, -9.5 + tilted.z));
        }
        for i in 0..ring_segments {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % ring_segments];
            let seg = build_lit_prism_segment_mesh_with_material(
                p0, p1, tube_r, ring_color, light_dir, view_dir, MAT_METAL, gpu_shaded,
            );
            draw_mesh(&seg);
        }
    }

    if gpu_shaded {
        gl_use_default_material();
    }
    set_default_camera();
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelFlipTransition {
    previous_key: String,
    active_key: String,
    progress: f32,
}

impl PanelFlipTransition {
    pub fn new(initial_key: &str) -> Self {
        Self {
            previous_key: initial_key.to_string(),
            active_key: initial_key.to_string(),
            progress: 1.0,
        }
    }

    pub fn update(&mut self, key: &str, dt_seconds: f32) {
        let dt = if dt_seconds.is_finite() {
            dt_seconds.max(0.0)
        } else {
            0.0
        };
        if key != self.active_key {
            self.previous_key.clear();
            self.previous_key.push_str(&self.active_key);
            self.active_key.clear();
            self.active_key.push_str(key);
            self.progress = 0.0;
        } else if self.progress < 1.0 {
            self.progress = (self.progress + dt / PANEL_FLIP_DURATION_SECONDS).min(1.0);
        }
    }

    pub fn previous_key(&self) -> &str {
        &self.previous_key
    }

    pub fn active_key(&self) -> &str {
        &self.active_key
    }

    pub fn progress(&self) -> f32 {
        self.progress
    }

    pub fn is_animating(&self) -> bool {
        self.progress < 1.0
    }

    pub fn flip_angle_rad(&self) -> f32 {
        let clamped = if self.progress.is_finite() {
            self.progress.clamp(0.0, 1.0)
        } else {
            1.0
        };
        ease_in_out_cubic(clamped) * PI
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelSurfaceKey {
    Departures { site_id: u32, index: usize },
    StandingsFront,
    StandingsBack,
}

pub fn panel_texture_dimensions(
    logical_w: f32,
    logical_h: f32,
    dpi_scale: f32,
) -> Option<(u32, u32)> {
    if !logical_w.is_finite()
        || !logical_h.is_finite()
        || !dpi_scale.is_finite()
        || logical_w <= 0.0
        || logical_h <= 0.0
        || dpi_scale <= 0.0
    {
        return None;
    }

    let max_dim = MAX_PANEL_TEXTURE_DIM as f32;
    let px_w = (logical_w * dpi_scale).round().clamp(1.0, max_dim) as u32;
    let px_h = (logical_h * dpi_scale).round().clamp(1.0, max_dim) as u32;
    Some((px_w, px_h))
}

#[derive(Debug)]
struct CachedPanelTarget {
    target: RenderTarget,
    width: u32,
    height: u32,
}

#[derive(Debug, Default)]
pub struct PanelSurfaceCache {
    targets: HashMap<PanelSurfaceKey, CachedPanelTarget>,
}

impl PanelSurfaceCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn acquire(
        &mut self,
        key: PanelSurfaceKey,
        logical_w: f32,
        logical_h: f32,
        dpi_scale: f32,
    ) -> Option<RenderTarget> {
        let (px_w, px_h) = panel_texture_dimensions(logical_w, logical_h, dpi_scale)?;
        if let Some(cached) = self.targets.get(&key)
            && cached.width == px_w
            && cached.height == px_h
        {
            return Some(cached.target.clone());
        }

        let target = render_target_ex(
            px_w,
            px_h,
            RenderTargetParams {
                sample_count: 1,
                depth: false,
            },
        );
        target.texture.set_filter(FilterMode::Linear);
        self.targets.insert(
            key,
            CachedPanelTarget {
                target: target.clone(),
                width: px_w,
                height: px_h,
            },
        );
        Some(target)
    }
}

pub fn render_into_panel_target<F: FnOnce(f32, f32)>(
    target: &RenderTarget,
    logical_w: f32,
    logical_h: f32,
    clear_color: Color,
    draw: F,
) {
    if !logical_w.is_finite() || !logical_h.is_finite() || logical_w <= 0.0 || logical_h <= 0.0 {
        return;
    }

    let camera = Camera2D {
        target: vec2(logical_w * 0.5, logical_h * 0.5),
        zoom: vec2(2.0 / logical_w, -2.0 / logical_h),
        render_target: Some(target.clone()),
        ..Default::default()
    };
    set_camera(&camera);
    clear_background(clear_color);
    draw(logical_w, logical_h);
    set_default_camera();
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card3DPose {
    pub pitch_rad: f32,
    pub yaw_rad: f32,
    pub depth_thickness: f32,
    pub lift_z: f32,
}

fn sanitize_card_pose(pose: Card3DPose) -> Card3DPose {
    Card3DPose {
        pitch_rad: if pose.pitch_rad.is_finite() {
            pose.pitch_rad
        } else {
            0.0
        },
        yaw_rad: if pose.yaw_rad.is_finite() {
            pose.yaw_rad
        } else {
            0.0
        },
        depth_thickness: if pose.depth_thickness.is_finite() {
            pose.depth_thickness.abs()
        } else {
            0.0
        },
        lift_z: if pose.lift_z.is_finite() {
            pose.lift_z
        } else {
            0.0
        },
    }
}

fn transform_card_point(local: Vec3, pose: Card3DPose) -> Vec3 {
    let pitched = rotate_vec3_x(local, pose.pitch_rad);
    let yawed = rotate_vec3_y(pitched, pose.yaw_rad);
    yawed + vec3(0.0, 0.0, pose.lift_z)
}

fn transform_card_normal(local: Vec3, pose: Card3DPose) -> Vec3 {
    let pitched = rotate_vec3_x(local, pose.pitch_rad);
    rotate_vec3_y(pitched, pose.yaw_rad).normalize_or_zero()
}

pub fn is_card_face_visible(
    pose: Card3DPose,
    is_back_face: bool,
    camera_pos: Vec3,
    half_z: f32,
) -> bool {
    if !half_z.is_finite()
        || half_z < 0.0
        || !camera_pos.x.is_finite()
        || !camera_pos.y.is_finite()
        || !camera_pos.z.is_finite()
    {
        return false;
    }
    let safe_pose = sanitize_card_pose(pose);
    let (local_center, local_normal) = if is_back_face {
        (vec3(0.0, 0.0, -half_z), -Vec3::Z)
    } else {
        (vec3(0.0, 0.0, half_z), Vec3::Z)
    };
    let face_center = transform_card_point(local_center, safe_pose);
    let face_normal = transform_card_normal(local_normal, safe_pose);
    face_normal.dot(camera_pos - face_center) > 0.0
}

fn card_viewport_padding(card_w: f32, card_h: f32) -> (f32, f32) {
    let pad_x = (card_w * 0.04).clamp(8.0, 24.0).round();
    let pad_y = (card_h * 0.12).clamp(16.0, 36.0).round();
    (pad_x, pad_y)
}

pub fn padded_card_viewport(
    card_x: f32,
    card_y: f32,
    card_w: f32,
    card_h: f32,
    screen_w: f32,
    screen_h: f32,
) -> Option<(f32, f32, f32, f32)> {
    clamp_logical_rect(card_x, card_y, card_w, card_h, screen_w, screen_h)?;
    let (pad_x, pad_y) = card_viewport_padding(card_w, card_h);
    clamp_logical_rect(
        card_x - pad_x,
        card_y - pad_y,
        card_w + pad_x * 2.0,
        card_h + pad_y * 2.0,
        screen_w,
        screen_h,
    )
}

const CARD_REST_FRONT_HALF_Z: f32 = 0.03;

#[allow(clippy::too_many_arguments)]
pub fn card_3d_camera_for_viewport(
    card_x: f32,
    card_y: f32,
    card_w: f32,
    card_h: f32,
    vp_x: f32,
    vp_y: f32,
    vp_w: f32,
    vp_h: f32,
) -> (Camera3D, f32, f32) {
    let safe_card_x = if card_x.is_finite() { card_x } else { 0.0 };
    let safe_card_y = if card_y.is_finite() { card_y } else { 0.0 };
    let safe_card_w = if card_w.is_finite() {
        card_w.max(1.0)
    } else {
        1.0
    };
    let safe_card_h = if card_h.is_finite() {
        card_h.max(1.0)
    } else {
        1.0
    };
    let safe_vp_x = if vp_x.is_finite() { vp_x } else { safe_card_x };
    let safe_vp_y = if vp_y.is_finite() { vp_y } else { safe_card_y };
    let safe_vp_w = if vp_w.is_finite() {
        vp_w.max(1.0)
    } else {
        safe_card_w
    };
    let safe_vp_h = if vp_h.is_finite() {
        vp_h.max(1.0)
    } else {
        safe_card_h
    };

    let card_half_h = 1.0_f32;
    let card_half_w = safe_card_w / safe_card_h;
    let world_per_px = 2.0 / safe_card_h;

    let card_cx = safe_card_x + safe_card_w * 0.5;
    let card_cy = safe_card_y + safe_card_h * 0.5;
    let vp_cx = safe_vp_x + safe_vp_w * 0.5;
    let vp_cy = safe_vp_y + safe_vp_h * 0.5;
    let cam_x = (vp_cx - card_cx) * world_per_px;
    let cam_y = (card_cy - vp_cy) * world_per_px;

    let swing_margin = card_half_w.max(card_half_h) + 0.25;
    let cam_z = (24.0 * swing_margin).max(16.0);
    let rest_depth = (cam_z - CARD_REST_FRONT_HALF_Z).max(1.0);
    let vp_half_h_world = safe_vp_h / safe_card_h;
    let fovy = 2.0 * (vp_half_h_world / rest_depth).atan();
    let aspect = (safe_vp_w / safe_vp_h).max(0.05);
    let z_near = (cam_z - swing_margin * 1.5).max(0.5);
    let z_far = cam_z + swing_margin * 2.5 + 4.0;

    let camera = Camera3D {
        position: vec3(cam_x, cam_y, cam_z),
        target: vec3(cam_x, cam_y, 0.0),
        up: Vec3::Y,
        fovy,
        aspect: Some(aspect),
        projection: Projection::Perspective,
        z_near,
        z_far,
        ..Default::default()
    };

    (camera, card_half_w, card_half_h)
}

pub fn card_3d_camera(rect_w: f32, rect_h: f32) -> (Camera3D, f32, f32) {
    let safe_w = if rect_w.is_finite() {
        rect_w.max(1.0)
    } else {
        1.0
    };
    let safe_h = if rect_h.is_finite() {
        rect_h.max(1.0)
    } else {
        1.0
    };
    let (pad_x, pad_y) = card_viewport_padding(safe_w, safe_h);
    card_3d_camera_for_viewport(
        0.0,
        0.0,
        safe_w,
        safe_h,
        -pad_x,
        -pad_y,
        safe_w + pad_x * 2.0,
        safe_h + pad_y * 2.0,
    )
}

pub fn build_textured_card_face_mesh(
    half_w: f32,
    half_h: f32,
    half_z: f32,
    pose: Card3DPose,
    is_back_face: bool,
    texture: Option<Texture2D>,
) -> Mesh {
    if !half_w.is_finite()
        || !half_h.is_finite()
        || !half_z.is_finite()
        || half_w <= 0.0
        || half_h <= 0.0
        || half_z < 0.0
    {
        return empty_mesh();
    }

    let safe_pose = sanitize_card_pose(pose);
    let (local_corners, local_normal) = if is_back_face {
        (
            [
                (vec3(half_w, half_h, -half_z), vec2(0.0, 1.0)),
                (vec3(half_w, -half_h, -half_z), vec2(0.0, 0.0)),
                (vec3(-half_w, -half_h, -half_z), vec2(1.0, 0.0)),
                (vec3(-half_w, half_h, -half_z), vec2(1.0, 1.0)),
            ],
            -Vec3::Z,
        )
    } else {
        (
            [
                (vec3(-half_w, half_h, half_z), vec2(0.0, 1.0)),
                (vec3(-half_w, -half_h, half_z), vec2(0.0, 0.0)),
                (vec3(half_w, -half_h, half_z), vec2(1.0, 0.0)),
                (vec3(half_w, half_h, half_z), vec2(1.0, 1.0)),
            ],
            Vec3::Z,
        )
    };

    let world_normal = transform_card_normal(local_normal, safe_pose);
    let white = Color::new(1.0, 1.0, 1.0, 1.0);
    let vertices = local_corners
        .into_iter()
        .map(|(local_pos, uv)| {
            vertex_with_normal(
                transform_card_point(local_pos, safe_pose),
                uv,
                white,
                world_normal,
                MAT_MATTE,
            )
        })
        .collect();

    Mesh {
        vertices,
        indices: vec![0, 1, 2, 0, 2, 3],
        texture,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_card_frame_mesh(
    half_w: f32,
    half_h: f32,
    half_z: f32,
    pose: Card3DPose,
    light_dir: Vec3,
    view_dir: Vec3,
    gpu_shaded: bool,
) -> Mesh {
    if !half_w.is_finite()
        || !half_h.is_finite()
        || !half_z.is_finite()
        || half_w <= 0.0
        || half_h <= 0.0
        || half_z <= 0.0
    {
        return empty_mesh();
    }

    let safe_pose = sanitize_card_pose(pose);
    let base_color = Color::new(0.42, 0.54, 0.70, 0.95);
    let walls: [([Vec3; 4], Vec3); 4] = [
        (
            [
                vec3(-half_w, half_h, half_z),
                vec3(half_w, half_h, half_z),
                vec3(half_w, half_h, -half_z),
                vec3(-half_w, half_h, -half_z),
            ],
            Vec3::Y,
        ),
        (
            [
                vec3(-half_w, -half_h, -half_z),
                vec3(half_w, -half_h, -half_z),
                vec3(half_w, -half_h, half_z),
                vec3(-half_w, -half_h, half_z),
            ],
            -Vec3::Y,
        ),
        (
            [
                vec3(half_w, -half_h, half_z),
                vec3(half_w, -half_h, -half_z),
                vec3(half_w, half_h, -half_z),
                vec3(half_w, half_h, half_z),
            ],
            Vec3::X,
        ),
        (
            [
                vec3(-half_w, -half_h, -half_z),
                vec3(-half_w, -half_h, half_z),
                vec3(-half_w, half_h, half_z),
                vec3(-half_w, half_h, -half_z),
            ],
            -Vec3::X,
        ),
    ];

    let mut builder = MeshBuilder::with_capacity(16, 24);
    for (corners, local_normal) in walls {
        let world_normal = transform_card_normal(local_normal, safe_pose);
        let color = if gpu_shaded {
            base_color
        } else {
            shade_triangle_color(base_color, world_normal, light_dir, view_dir, 0.28, 0.45)
        };
        let p0 = transform_card_point(corners[0], safe_pose);
        let p1 = transform_card_point(corners[1], safe_pose);
        let p2 = transform_card_point(corners[2], safe_pose);
        let p3 = transform_card_point(corners[3], safe_pose);
        builder.push_quad_with_normals(
            p0,
            p1,
            p2,
            p3,
            world_normal,
            world_normal,
            world_normal,
            world_normal,
            MAT_METAL,
            color,
        );
    }

    builder.build()
}

#[allow(clippy::too_many_arguments)]
pub fn render_textured_slab_3d(
    shaders: &ShaderBank,
    front_texture: Texture2D,
    back_texture: Option<Texture2D>,
    pose: Card3DPose,
    orbit_time_s: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let screen_w = screen_width();
    let screen_h = screen_height();
    let Some((vp_x, vp_y, vp_w, vp_h)) =
        padded_card_viewport(x, y, width, height, screen_w, screen_h)
    else {
        return;
    };
    let Some(viewport) = viewport_rect_to_gl(vp_x, vp_y, vp_w, vp_h, screen_h, screen_dpi_scale())
    else {
        return;
    };

    let safe_time = if orbit_time_s.is_finite() {
        orbit_time_s
    } else {
        0.0
    };
    let safe_pose = sanitize_card_pose(pose);
    let half_z = (safe_pose.depth_thickness * 0.5).clamp(0.005, 0.25);

    let (mut camera, card_half_w, card_half_h) =
        card_3d_camera_for_viewport(x, y, width, height, vp_x, vp_y, vp_w, vp_h);
    camera.viewport = Some(viewport);

    let light_dir = vec3(0.32 + (safe_time * 0.25).sin() * 0.14, 0.62, 0.72).normalize();
    let view_dir = (camera.position - camera.target).normalize_or_zero();

    set_camera(&camera);

    let shadow_half_w = card_half_w * safe_pose.yaw_rad.cos().abs().max(0.18);
    let shadow_y_offset = -0.055;
    let back_swing = card_half_w * safe_pose.yaw_rad.sin().abs()
        + card_half_h * safe_pose.pitch_rad.sin().abs()
        + half_z;
    let shadow_z = safe_pose.lift_z - back_swing - 0.14;
    let shadow_color = Color::new(0.01, 0.02, 0.05, 0.34);
    let mut shadow_builder = MeshBuilder::with_capacity(4, 6);
    shadow_builder.push_quad_with_normals(
        vec3(-shadow_half_w, card_half_h + shadow_y_offset, shadow_z),
        vec3(-shadow_half_w, -card_half_h + shadow_y_offset, shadow_z),
        vec3(shadow_half_w, -card_half_h + shadow_y_offset, shadow_z),
        vec3(shadow_half_w, card_half_h + shadow_y_offset, shadow_z),
        Vec3::Z,
        Vec3::Z,
        Vec3::Z,
        Vec3::Z,
        MAT_MATTE,
        shadow_color,
    );
    let shadow_mesh = shadow_builder.build();
    draw_mesh(&shadow_mesh);

    let pbr_gpu = shaders.pbr_material().is_some();
    if let Some(pbr) = shaders.pbr_material() {
        shaders.apply_pbr_uniforms(
            light_dir,
            camera.position,
            Color::new(1.0, 0.97, 0.92, 1.0),
            Color::new(0.44, 0.68, 0.96, 1.0),
            Color::new(0.05, 0.09, 0.16, 1.0),
            safe_time,
        );
        gl_use_material(pbr);
    }
    let frame_mesh = build_card_frame_mesh(
        card_half_w,
        card_half_h,
        half_z,
        safe_pose,
        light_dir,
        view_dir,
        pbr_gpu,
    );
    draw_mesh(&frame_mesh);
    if pbr_gpu {
        gl_use_default_material();
    }

    if let Some(glass) = shaders.glass_card_material() {
        shaders.apply_glass_card_uniforms(
            light_dir,
            camera.position,
            Color::new(0.95, 0.98, 1.0, 1.0),
            Color::new(0.45, 0.74, 1.0, 1.0),
            0.86,
        );
        gl_use_material(glass);
    }
    if is_card_face_visible(safe_pose, false, camera.position, half_z) {
        let front_mesh = build_textured_card_face_mesh(
            card_half_w,
            card_half_h,
            half_z,
            safe_pose,
            false,
            Some(front_texture),
        );
        draw_mesh(&front_mesh);
    }
    if let Some(back_tex) = back_texture
        && is_card_face_visible(safe_pose, true, camera.position, half_z)
    {
        let back_mesh = build_textured_card_face_mesh(
            card_half_w,
            card_half_h,
            half_z,
            safe_pose,
            true,
            Some(back_tex),
        );
        draw_mesh(&back_mesh);
    }

    gl_use_default_material();
    set_default_camera();
}
