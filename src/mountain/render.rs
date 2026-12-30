//! Software rendering for the Overworld mountain and its particle layers.

use std::f32::consts::{PI, TAU};

use crate::atlas::Image;
use crate::menu::{Wiggler, cube_in_out, cube_out};
use crate::player::{Vec2, vec2};
use crate::runtime::{DELTA, Random};

use super::assets::Mesh;
use super::{Art, Camera, Light, Mountain, Rotation, V3};

const NEAR: f32 = 0.25;
const FAR: f32 = 50.0;
const FOV: f32 = PI / 4.0;
const SNOW_FOV: f32 = PI * 5.0 / 16.0;
const STAR_CENTRE: V3 = V3(0.0, 32.0, 0.0);

pub(super) struct Scratch {
    width: usize,
    height: usize,
    depth: Vec<f32>,
    blur_a: Vec<[f32; 4]>,
    blur_b: Vec<[f32; 4]>,
}

impl Scratch {
    pub(super) fn new() -> Self {
        Self { width: 0, height: 0, depth: Vec::new(), blur_a: Vec::new(), blur_b: Vec::new() }
    }

    fn ensure(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        let half_width = width.div_ceil(2).max(1);
        let half_height = height.div_ceil(2).max(1);
        self.depth = vec![1.0; width * height];
        self.blur_a = vec![[0.0; 4]; half_width * half_height];
        self.blur_b = vec![[0.0; 4]; half_width * half_height];
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cull {
    None,
    /// CullClockwiseFace: clockwise faces in screen space are dropped.
    Clockwise,
    /// CullCounterClockwiseFace: counter-clockwise faces are dropped.
    CounterClockwise,
}

#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub view: V3,
    pub uv: Vec2,
    pub model: V3,
    pub color: [f32; 4],
}

impl Vertex {
    fn blank() -> Self {
        Self { view: V3(0.0, 0.0, 0.0), uv: Vec2::ZERO, model: V3(0.0, 0.0, 0.0), color: [0.0; 4] }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Projected {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub inv_w: f32,
    pub uv: Vec2,
    pub model: V3,
    pub color: [f32; 4],
}

#[derive(Clone, Copy)]
pub(super) struct Projection {
    x_scale: f32,
    y_scale: f32,
    near: f32,
    far: f32,
    width: f32,
    height: f32,
}

impl Projection {
    pub(super) fn new(fov: f32, aspect: f32, near: f32, far: f32, width: usize, height: usize) -> Self {
        let y_scale = 1.0 / (fov * 0.5).tan();
        let x_scale = y_scale / aspect;
        Self { x_scale, y_scale, near, far, width: width as f32, height: height as f32 }
    }

    #[cfg(test)]
    /// Projects a view-space point to screen coordinates and NDC depth.
    pub(super) fn project_point(&self, view: V3) -> Option<(f32, f32, f32)> {
        let w = -view.2;
        if w <= 0.0 {
            return None;
        }
        let ndc_x = view.0 * self.x_scale / w;
        let ndc_y = view.1 * self.y_scale / w;
        let ndc_z = self.far * (view.2 + self.near) / ((self.near - self.far) * w);
        Some(((ndc_x * 0.5 + 0.5) * self.width, (0.5 - ndc_y * 0.5) * self.height, ndc_z))
    }

    fn project(&self, vertex: Vertex) -> Option<Projected> {
        let w = -vertex.view.2;
        if w <= 0.0 {
            return None;
        }
        let ndc_x = vertex.view.0 * self.x_scale / w;
        let ndc_y = vertex.view.1 * self.y_scale / w;
        let z = self.far * (vertex.view.2 + self.near) / ((self.near - self.far) * w);
        Some(Projected {
            x: (ndc_x * 0.5 + 0.5) * self.width,
            y: (0.5 - ndc_y * 0.5) * self.height,
            z,
            inv_w: 1.0 / w,
            uv: vertex.uv,
            model: vertex.model,
            color: vertex.color,
        })
    }
}

fn lerp_vertex(a: Vertex, b: Vertex, t: f32) -> Vertex {
    let mix = |from: f32, to: f32| from + (to - from) * t;
    Vertex {
        view: a.view + (b.view - a.view) * t,
        uv: vec2(mix(a.uv.x, b.uv.x), mix(a.uv.y, b.uv.y)),
        model: a.model + (b.model - a.model) * t,
        color: [
            mix(a.color[0], b.color[0]),
            mix(a.color[1], b.color[1]),
            mix(a.color[2], b.color[2]),
            mix(a.color[3], b.color[3]),
        ],
    }
}

/// Clips a triangle against the near plane in view space.
pub(super) fn clip_near(input: [Vertex; 3]) -> ([Vertex; 4], usize) {
    let mut output = [Vertex::blank(); 4];
    let mut count = 0;
    let inside = |v: &Vertex| v.view.2 <= -NEAR;
    for index in 0..3 {
        let a = input[index];
        let b = input[(index + 1) % 3];
        let a_in = inside(&a);
        let b_in = inside(&b);
        if a_in {
            output[count] = a;
            count += 1;
        }
        if a_in != b_in {
            let t = (-NEAR - a.view.2) / (b.view.2 - a.view.2);
            output[count] = lerp_vertex(a, b, t);
            count += 1;
        }
    }
    (output, count)
}

fn edge(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

fn top_left(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
    (by == ay && bx > ax) || by < ay
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

pub(super) fn raster_triangle<F: FnMut(Vec2, V3, [f32; 4]) -> [f32; 4]>(
    pixels: &mut [[u8; 4]],
    depth: &mut [f32],
    width: usize,
    height: usize,
    mut v: [Projected; 3],
    cull: Cull,
    depth_write: bool,
    blend: bool,
    mut shade: F,
) {
    let mut area = edge(v[0].x, v[0].y, v[1].x, v[1].y, v[2].x, v[2].y);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    match cull {
        Cull::None => {}
        Cull::Clockwise if area > 0.0 => return,
        Cull::CounterClockwise if area < 0.0 => return,
        _ => {}
    }
    if area < 0.0 {
        let middle = v[1];
        v[1] = v[2];
        v[2] = middle;
        area = -area;
    }
    let min_x = v[0].x.min(v[1].x).min(v[2].x).floor().max(0.0) as i32;
    let max_x = v[0].x.max(v[1].x).max(v[2].x).ceil().min(width as f32 - 1.0) as i32;
    let min_y = v[0].y.min(v[1].y).min(v[2].y).floor().max(0.0) as i32;
    let max_y = v[0].y.max(v[1].y).max(v[2].y).ceil().min(height as f32 - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }

    // Edge functions for the three barycentric weights. The first is opposite
    // v[0] (edge v[1] -> v[2]), then v[2] -> v[0], then v[0] -> v[1].
    let edges = [
        (v[1].x, v[1].y, v[2].x, v[2].y),
        (v[2].x, v[2].y, v[0].x, v[0].y),
        (v[0].x, v[0].y, v[1].x, v[1].y),
    ];
    let px = min_x as f32 + 0.5;
    let py = min_y as f32 + 0.5;
    let mut values = [0.0_f32; 3];
    let mut steps_x = [0.0_f32; 3];
    let mut steps_y = [0.0_f32; 3];
    let mut corners = [false; 3];
    for (index, &(ax, ay, bx, by)) in edges.iter().enumerate() {
        let dx = bx - ax;
        let dy = by - ay;
        values[index] = edge(ax, ay, bx, by, px, py);
        steps_x[index] = -dy;
        steps_y[index] = dx;
        corners[index] = top_left(ax, ay, bx, by);
    }
    let inv_area = 1.0 / area;
    for y in min_y..=max_y {
        let mut e = values;
        for x in min_x..=max_x {
            let mut inside = true;
            for index in 0..3 {
                if !(e[index] > 0.0 || (e[index] == 0.0 && corners[index])) {
                    inside = false;
                    break;
                }
            }
            if inside {
                let w0 = e[0] * inv_area;
                let w1 = e[1] * inv_area;
                let w2 = e[2] * inv_area;
                let index = y as usize * width + x as usize;
                let z = w0 * v[0].z + w1 * v[1].z + w2 * v[2].z;
                if z <= depth[index] {
                    let iw0 = w0 * v[0].inv_w;
                    let iw1 = w1 * v[1].inv_w;
                    let iw2 = w2 * v[2].inv_w;
                    let inv_w = iw0 + iw1 + iw2;
                    if inv_w > 0.0 {
                        let scale = 1.0 / inv_w;
                        let uv = (v[0].uv * iw0 + v[1].uv * iw1 + v[2].uv * iw2) * scale;
                        let model = (v[0].model * iw0 + v[1].model * iw1 + v[2].model * iw2) * scale;
                        let color = [
                            (v[0].color[0] * iw0 + v[1].color[0] * iw1 + v[2].color[0] * iw2) * scale,
                            (v[0].color[1] * iw0 + v[1].color[1] * iw1 + v[2].color[1] * iw2) * scale,
                            (v[0].color[2] * iw0 + v[1].color[2] * iw1 + v[2].color[2] * iw2) * scale,
                            (v[0].color[3] * iw0 + v[1].color[3] * iw1 + v[2].color[3] * iw2) * scale,
                        ];
                        let shaded = shade(uv, model, color);
                        if blend {
                            let under = pixels[index];
                            let keep = 1.0 - shaded[3].clamp(0.0, 1.0);
                            let out = [
                                shaded[0] + under[0] as f32 / 255.0 * keep,
                                shaded[1] + under[1] as f32 / 255.0 * keep,
                                shaded[2] + under[2] as f32 / 255.0 * keep,
                                shaded[3] + under[3] as f32 / 255.0 * keep,
                            ];
                            pixels[index] = [
                                to_byte(out[0]),
                                to_byte(out[1]),
                                to_byte(out[2]),
                                to_byte(out[3]),
                            ];
                        } else {
                            pixels[index] = [
                                to_byte(shaded[0]),
                                to_byte(shaded[1]),
                                to_byte(shaded[2]),
                                to_byte(shaded[3]),
                            ];
                        }
                        if depth_write {
                            depth[index] = z;
                        }
                    }
                }
            }
            for index in 0..3 {
                e[index] += steps_x[index];
            }
        }
        for index in 0..3 {
            values[index] += steps_y[index];
        }
    }
}

fn texel(texture: &Image, x: i32, y: i32, wrap: bool) -> [f32; 4] {
    let width = texture.width as i32;
    let height = texture.height as i32;
    if width <= 0 || height <= 0 {
        return [0.0; 4];
    }
    let x = if wrap { x.rem_euclid(width) } else { x.clamp(0, width - 1) };
    let y = if wrap { y.rem_euclid(height) } else { y.clamp(0, height - 1) };
    let at = (y as usize * texture.width as usize + x as usize) * 4;
    let pixels = &texture.rgba[at..at + 4];
    [
        pixels[0] as f32 / 255.0,
        pixels[1] as f32 / 255.0,
        pixels[2] as f32 / 255.0,
        pixels[3] as f32 / 255.0,
    ]
}

fn sample(texture: &Image, u: f32, v: f32, wrap: bool) -> [f32; 4] {
    if texture.width == 0 || texture.height == 0 {
        return [0.0; 4];
    }
    let fx = u * texture.width as f32 - 0.5;
    let fy = v * texture.height as f32 - 0.5;
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let a = texel(texture, x0, y0, wrap);
    let b = texel(texture, x0 + 1, y0, wrap);
    let c = texel(texture, x0, y0 + 1, wrap);
    let d = texel(texture, x0 + 1, y0 + 1, wrap);
    let mix = |one: f32, two: f32, three: f32, four: f32| {
        let top = one + (two - one) * tx;
        let bottom = three + (four - three) * tx;
        top + (bottom - top) * ty
    };
    [
        mix(a[0], b[0], c[0], d[0]),
        mix(a[1], b[1], c[1], d[1]),
        mix(a[2], b[2], c[2], d[2]),
        mix(a[3], b[3], c[3], d[3]),
    ]
}

fn clamped_map(value: f32, min: f32, max: f32) -> f32 {
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

fn yoyo(value: f32) -> f32 {
    if value <= 0.5 { value * 2.0 } else { 1.0 - (value - 0.5) * 2.0 }
}

fn fog_amount(model: V3) -> f32 {
    let length = (model.0 * model.0 + model.2 * model.2).sqrt();
    ((length / 18.0 - 0.25) * (4.0 / 3.0)).clamp(0.0, 1.0)
}

const FOG_COLORS: [[f32; 3]; 3] = [
    [1.0 / 255.0, 8.0 / 255.0, 23.0 / 255.0],
    [19.0 / 255.0, 32.0 / 255.0, 62.0 / 255.0],
    [40.0 / 255.0, 26.0 / 255.0, 53.0 / 255.0],
];

pub(super) fn fog_color(light: &Light) -> [f32; 3] {
    let from = FOG_COLORS[light.current % 3];
    let to = FOG_COLORS[light.next % 3];
    let t = light.mix;
    [
        from[0] + (to[0] - from[0]) * t,
        from[1] + (to[1] - from[1]) * t,
        from[2] + (to[2] - from[2]) * t,
    ]
}

pub(super) fn core_wall_offset(door: f32) -> V3 {
    V3(1.5, -1.5, -1.0) * cube_in_out(door.clamp(0.0, 1.0))
}

#[derive(Clone, Copy)]
enum ViewMap {
    Camera { eye: V3, rotation: Rotation },
    Star { eye: V3, rotation: Rotation },
}

impl ViewMap {
    fn map(self, point: V3) -> V3 {
        match self {
            Self::Camera { eye, rotation } => rotation.inverse_rotate(point - eye),
            Self::Star { eye, rotation } => {
                rotation.inverse_rotate(point + STAR_CENTRE - eye)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum MeshTransform {
    Identity,
    Translate(V3),
    Bird(f32),
}

impl MeshTransform {
    fn apply(self, point: V3) -> V3 {
        match self {
            Self::Identity => point,
            Self::Translate(offset) => point + offset,
            Self::Bird(rot) => {
                let scaled = point * 0.25;
                let (sin, cos) = ((rot * 2.0).cos() * 0.5).sin_cos();
                let scaled = scaled.rotate_z((sin, cos));
                let (sin, cos) = (0.4 + rot.sin() * 0.05).sin_cos();
                let scaled = scaled.rotate_x((sin, cos));
                let (sin, cos) = (-rot - PI / 2.0).sin_cos();
                let scaled = scaled.rotate_y((sin, cos));
                scaled + V3(rot.cos() * 2.2, 31.0 + (rot * 2.0).sin() * 0.8, rot.sin() * 2.2)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mesh(
    pixels: &mut [[u8; 4]],
    depth: &mut [f32],
    width: usize,
    height: usize,
    projection: &Projection,
    view: ViewMap,
    mesh: &Mesh,
    transform: MeshTransform,
    texture_a: &Image,
    texture_b: Option<&Image>,
    mix: f32,
    fog: [f32; 3],
    cull: Cull,
) {
    for face in &mesh.faces {
        let mut triangle = [Vertex::blank(); 3];
        for (corner, &(position, uv)) in face.iter().enumerate() {
            let model = mesh.positions[position];
            let world = transform.apply(model);
            let view_position = view.map(world);
            triangle[corner] = Vertex {
                view: view_position,
                uv,
                model,
                color: [1.0, 1.0, 1.0, 1.0],
            };
        }
        let (clipped, count) = clip_near(triangle);
        for index in 1..count.saturating_sub(1) {
            let Some(a) = projection.project(clipped[0]) else { continue };
            let Some(b) = projection.project(clipped[index]) else { continue };
            let Some(c) = projection.project(clipped[index + 1]) else { continue };
            let mut shade = |uv: Vec2, model: V3, _color: [f32; 4]| -> [f32; 4] {
                let mut sampled = sample(texture_a, uv.x, uv.y, false);
                if let Some(other) = texture_b {
                    let next = sample(other, uv.x, uv.y, false);
                    for channel in 0..4 {
                        sampled[channel] += (next[channel] - sampled[channel]) * mix;
                    }
                }
                let amount = fog_amount(model);
                [
                    sampled[0] + (fog[0] - sampled[0]) * amount,
                    sampled[1] + (fog[1] - sampled[1]) * amount,
                    sampled[2] + (fog[2] - sampled[2]) * amount,
                    1.0,
                ]
            };
            raster_triangle(
                &mut *pixels,
                &mut *depth,
                width,
                height,
                [a, b, c],
                cull,
                true,
                false,
                &mut shade,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_skybox(
    pixels: &mut [[u8; 4]],
    depth: &mut [f32],
    width: usize,
    height: usize,
    projection: &Projection,
    rotation: Rotation,
    eye_y: f32,
    texture: &Image,
    tint: [f32; 4],
) {
    let offset = V3(0.0, 5.0 - eye_y * 1.1, 0.0);
    let size = 25.0;
    let at = V3(-size, size, -size);
    let bt = V3(size, size, -size);
    let ct = V3(size, size, size);
    let dt = V3(-size, size, size);
    let ab = V3(-size, -size, -size);
    let bb = V3(size, -size, -size);
    let cb = V3(size, -size, size);
    let db = V3(-size, -size, size);
    let faces = [
        (0.0, 0.0, 820.0, 820.0, at, bt, ct, dt),
        (2460.0, 0.0, 820.0, 820.0, bt, at, ab, bb),
        (820.0, 0.0, 820.0, 820.0, dt, ct, cb, db),
        (3280.0, 0.0, 819.0, 820.0, ct, bt, bb, cb),
        (1640.0, 0.0, 820.0, 820.0, at, dt, db, ab),
    ];
    let texture_width = texture.width as f32;
    let texture_height = texture.height as f32;
    if texture_width <= 0.0 || texture_height <= 0.0 {
        return;
    }
    for (left, top, face_width, face_height, a, b, c, d) in faces {
        let left_uv = (left + 1.0) / texture_width;
        let top_uv = (top + 1.0) / texture_height;
        let right_edge = (left + face_width).min(texture_width);
        let bottom_edge = (top + face_height).min(texture_height);
        let right_uv = (right_edge - 1.0) / texture_width;
        let bottom_uv = (bottom_edge - 1.0) / texture_height;
        let corners = [
            (a, vec2(left_uv, top_uv)),
            (b, vec2(right_uv, top_uv)),
            (c, vec2(right_uv, bottom_uv)),
            (d, vec2(left_uv, bottom_uv)),
        ];
        let vertices = corners.map(|(point, uv)| Vertex {
            view: rotation.inverse_rotate(point + offset),
            uv,
            model: V3(0.0, 0.0, 0.0),
            color: tint,
        });
        for triangle in [[0, 1, 2], [0, 2, 3]] {
            let input = [vertices[triangle[0]], vertices[triangle[1]], vertices[triangle[2]]];
            let (clipped, count) = clip_near(input);
            for index in 1..count.saturating_sub(1) {
                let Some(a) = projection.project(clipped[0]) else { continue };
                let Some(b) = projection.project(clipped[index]) else { continue };
                let Some(c) = projection.project(clipped[index + 1]) else { continue };
                let mut shade = |uv: Vec2, _model: V3, color: [f32; 4]| -> [f32; 4] {
                    let sampled = sample(texture, uv.x, uv.y, false);
                    [
                        sampled[0] * color[0],
                        sampled[1] * color[1],
                        sampled[2] * color[2],
                        sampled[3] * color[3],
                    ]
                };
                raster_triangle(
                    &mut *pixels,
                    &mut *depth,
                    width,
                    height,
                    [a, b, c],
                    Cull::None,
                    true,
                    true,
                    &mut shade,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ring(
    pixels: &mut [[u8; 4]],
    depth: &mut [f32],
    width: usize,
    height: usize,
    projection: &Projection,
    view: ViewMap,
    top: f32,
    bottom: f32,
    distance: f32,
    wavy: f32,
    steps: usize,
    texture_scale: f32,
    top_color: [f32; 4],
    bottom_color: [f32; 4],
    texture: &Image,
    u_offset: f32,
    cull: Cull,
) {
    let tx_top = (1.0 - texture_scale) * 0.5 + 0.01;
    let tx_bottom = 1.0 - (1.0 - texture_scale) * 0.5;
    let wave_height = (top - bottom).abs() * 0.4;
    for step in 0..steps {
        let last_percent = (step as f32 - 1.0) / steps as f32;
        let next_percent = step as f32 / steps as f32;
        let last_angle = crate::runtime::calc::angle_to_vector(last_percent * TAU, distance);
        let next_angle = crate::runtime::calc::angle_to_vector(next_percent * TAU, distance);
        let wave = |percent: f32| {
            if wavy > 0.0 {
                (percent * TAU * 3.0 + wavy).sin() * wave_height
            } else {
                0.0
            }
        };
        let last_wave = wave(last_percent);
        let next_wave = wave(next_percent);
        let make = |point: V3, u: f32, v: f32, color: [f32; 4]| Vertex {
            view: view.map(point),
            uv: vec2(u + u_offset, v),
            model: V3(0.0, 0.0, 0.0),
            color,
        };
        let v0 = make(V3(last_angle.x, top + last_wave, last_angle.y), last_percent * texture_scale, tx_top, top_color);
        let v1 = make(V3(next_angle.x, top + next_wave, next_angle.y), next_percent * texture_scale, tx_top, top_color);
        let v2 = make(V3(next_angle.x, bottom + next_wave, next_angle.y), next_percent * texture_scale, tx_bottom, bottom_color);
        let v3 = make(V3(last_angle.x, bottom + last_wave, last_angle.y), last_percent * texture_scale, tx_bottom, bottom_color);
        for triangle in [[v0, v1, v2], [v0, v2, v3]] {
            let (clipped, count) = clip_near(triangle);
            for index in 1..count.saturating_sub(1) {
                let Some(a) = projection.project(clipped[0]) else { continue };
                let Some(b) = projection.project(clipped[index]) else { continue };
                let Some(c) = projection.project(clipped[index + 1]) else { continue };
                let mut shade = |uv: Vec2, _model: V3, color: [f32; 4]| -> [f32; 4] {
                    let sampled = sample(texture, uv.x, uv.y, true);
                    [
                        sampled[0] * color[0],
                        sampled[1] * color[1],
                        sampled[2] * color[2],
                        sampled[3] * color[3],
                    ]
                };
                raster_triangle(
                    &mut *pixels,
                    &mut *depth,
                    width,
                    height,
                    [a, b, c],
                    cull,
                    true,
                    true,
                    &mut shade,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_billboard(
    pixels: &mut [[u8; 4]],
    depth: &mut [f32],
    width: usize,
    height: usize,
    projection: &Projection,
    view: ViewMap,
    texture: &Image,
    position: V3,
    size: Vec2,
    scale: Vec2,
    color: [f32; 4],
    left: V3,
    up: V3,
) {
    let horizontal = left * (size.x * scale.x);
    let vertical = up * (size.y * scale.y);
    let right = horizontal * -1.0;
    let down = vertical * -1.0;
    let corners = [
        (position + horizontal + down, vec2(0.0, 1.0)),
        (position + horizontal + vertical, vec2(0.0, 0.0)),
        (position + right + vertical, vec2(1.0, 0.0)),
        (position + right + down, vec2(1.0, 1.0)),
    ];
    let vertices = corners.map(|(point, uv)| Vertex {
        view: view.map(point),
        uv,
        model: V3(0.0, 0.0, 0.0),
        color,
    });
    for triangle in [[0, 1, 2], [0, 2, 3]] {
        let input = [vertices[triangle[0]], vertices[triangle[1]], vertices[triangle[2]]];
        let (clipped, count) = clip_near(input);
        for index in 1..count.saturating_sub(1) {
            let Some(a) = projection.project(clipped[0]) else { continue };
            let Some(b) = projection.project(clipped[index]) else { continue };
            let Some(c) = projection.project(clipped[index + 1]) else { continue };
            let mut shade = |uv: Vec2, _model: V3, color: [f32; 4]| -> [f32; 4] {
                let sampled = sample(texture, uv.x, uv.y, false);
                [
                    sampled[0] * color[0],
                    sampled[1] * color[1],
                    sampled[2] * color[2],
                    sampled[3] * color[3],
                ]
            };
            raster_triangle(
                &mut *pixels,
                &mut *depth,
                width,
                height,
                [a, b, c],
                Cull::None,
                false,
                true,
                &mut shade,
            );
        }
    }
}

fn billboard_axes(rotation: Rotation) -> (V3, V3) {
    let forward = rotation.forward();
    let zaxis = (forward * -1.0).unit();
    let xaxis = V3::UP.cross(zaxis).unit();
    let yaxis = zaxis.cross(xaxis);
    (xaxis * -1.0, yaxis)
}

fn blur_and_composite(
    pixels: &mut [[u8; 4]],
    width: usize,
    height: usize,
    blur_a: &mut [[f32; 4]],
    blur_b: &mut [[f32; 4]],
) {
    let half_width = width.div_ceil(2).max(1);
    let half_height = height.div_ceil(2).max(1);
    const WEIGHTS: [(i32, f32); 5] = [(-4, 0.15), (-2, 0.20), (0, 0.30), (2, 0.20), (4, 0.15)];
    // Horizontal half-size pass over the full-size scene.
    for y in 0..half_height {
        let v = (y as f32 + 0.5) / half_height as f32;
        for x in 0..half_width {
            let u = (x as f32 + 0.5) / half_width as f32;
            let mut sum = [0.0_f32; 4];
            for (offset, weight) in WEIGHTS {
                let su = u + offset as f32 / half_width as f32;
                let sx = ((su * width as f32).floor() as i32).clamp(0, width as i32 - 1) as usize;
                let sy = ((v * height as f32).floor() as i32).clamp(0, height as i32 - 1) as usize;
                let pixel = pixels[sy * width + sx];
                for channel in 0..4 {
                    sum[channel] += pixel[channel] as f32 / 255.0 * weight;
                }
            }
            let distance = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            let fade = 1.0 - 0.75 * (1.0 - distance);
            blur_a[y * half_width + x] =
                [sum[0] * fade, sum[1] * fade, sum[2] * fade, sum[3] * fade];
        }
    }
    // Vertical half-size pass.
    for y in 0..half_height {
        let v = (y as f32 + 0.5) / half_height as f32;
        for x in 0..half_width {
            let u = (x as f32 + 0.5) / half_width as f32;
            let mut sum = [0.0_f32; 4];
            for (offset, weight) in WEIGHTS {
                let sv = v + offset as f32 / half_height as f32;
                let sx = ((u * half_width as f32).floor() as i32).clamp(0, half_width as i32 - 1) as usize;
                let sy = ((sv * half_height as f32).floor() as i32).clamp(0, half_height as i32 - 1) as usize;
                let pixel = blur_a[sy * half_width + sx];
                for channel in 0..4 {
                    sum[channel] += pixel[channel] * weight;
                }
            }
            let distance = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            let fade = 1.0 - 0.75 * (1.0 - distance);
            blur_b[y * half_width + x] =
                [sum[0] * fade, sum[1] * fade, sum[2] * fade, sum[3] * fade];
        }
    }
    // Blurred light is drawn back over the sharp scene at double size.
    let blur: &[[f32; 4]] = &*blur_b;
    for y in 0..height {
        let v = (y as f32 + 0.5) / height as f32;
        let fy = v * half_height as f32 - 0.5;
        let y0 = fy.floor() as i32;
        let ty = fy - y0 as f32;
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let fx = u * half_width as f32 - 0.5;
            let x0 = fx.floor() as i32;
            let tx = fx - x0 as f32;
            let fetch = |x: i32, y: i32| {
                let x = x.clamp(0, half_width as i32 - 1) as usize;
                let y = y.clamp(0, half_height as i32 - 1) as usize;
                blur[y * half_width + x]
            };
            let a = fetch(x0, y0);
            let b = fetch(x0 + 1, y0);
            let c = fetch(x0, y0 + 1);
            let d = fetch(x0 + 1, y0 + 1);
            let mix = |one: f32, two: f32, three: f32, four: f32| {
                let top = one + (two - one) * tx;
                let bottom = three + (four - three) * tx;
                top + (bottom - top) * ty
            };
            let src = [
                mix(a[0], b[0], c[0], d[0]),
                mix(a[1], b[1], c[1], d[1]),
                mix(a[2], b[2], c[2], d[2]),
                mix(a[3], b[3], c[3], d[3]),
            ];
            let under = pixels[y * width + x];
            let keep = 1.0 - src[3].clamp(0.0, 1.0);
            pixels[y * width + x] = [
                to_byte(src[0] + under[0] as f32 / 255.0 * keep),
                to_byte(src[1] + under[1] as f32 / 255.0 * keep),
                to_byte(src[2] + under[2] as f32 / 255.0 * keep),
                to_byte(src[3] + under[3] as f32 / 255.0 * keep),
            ];
        }
    }
}

/// One extra billboard, drawn after the mountain's own billboards. The
/// reflection fall uses it for Maddy3D's `marker/Fall` frame.
pub(super) struct ExtraBillboard<'a> {
    pub(super) frame: &'a Image,
    pub(super) position: V3,
    pub(super) alpha: f32,
    pub(super) scale_factor: f32,
    pub(super) hide_down: f32,
    /// `Image.Size.Y`, fixed from the first frame's clip when Falling starts.
    pub(super) aspect: f32,
}

pub(super) fn draw(
    mountain: &Mountain,
    art: &Art,
    image: &mut Image,
    extra: Option<ExtraBillboard<'_>>,
) {
    let width = image.width as usize;
    let height = image.height as usize;
    if width == 0 || height == 0 || image.rgba.len() < width * height * 4 {
        return;
    }
    let pixels = image.rgba[..width * height * 4].as_chunks_mut::<4>().0;
    pixels.fill([0, 0, 0, 255]);
    let mut scratch = mountain.scratch.borrow_mut();
    scratch.ensure(width, height);
    let scratch = &mut *scratch;
    let half_width = width.div_ceil(2).max(1);
    let half_height = height.div_ceil(2).max(1);
    let depth = &mut scratch.depth[..width * height];
    depth.fill(1.0);
    let blur_a = &mut scratch.blur_a[..half_width * half_height];
    let blur_b = &mut scratch.blur_b[..half_width * half_height];

    let eye = mountain.camera.eye;
    let light = &mountain.light;
    let stars = light.stars;
    let rotation = light.rotation(mountain.camera.rotation);
    let projection = Projection::new(FOV, width as f32 / height as f32, NEAR, FAR, width, height);
    let fog = fog_color(light);
    let view = ViewMap::Camera { eye, rotation };

    if stars < 1.0 {
        let current_state = light.current % 3;
        let next_state = light.next % 3;
        let easing = light.current != light.next;
        draw_skybox(
            &mut *pixels, &mut *depth, width, height, &projection, rotation, eye.1,
            &art.states[current_state].sky, [1.0, 1.0, 1.0, 1.0],
        );
        if easing {
            let alpha = light.mix;
            draw_skybox(
                &mut *pixels, &mut *depth, width, height, &projection, rotation, eye.1,
                &art.states[next_state].sky, [alpha, alpha, alpha, alpha],
            );
        }
        let terrain_a = &art.states[current_state].terrain;
        let terrain_b = easing.then_some(&art.states[next_state].terrain);
        draw_mesh(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.terrain,
            MeshTransform::Identity, terrain_a, terrain_b, light.mix, fog, Cull::Clockwise,
        );
        let wall_offset = core_wall_offset(mountain.door);
        draw_mesh(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.wall,
            MeshTransform::Translate(wall_offset), terrain_a, terrain_b, light.mix, fog, Cull::Clockwise,
        );
        let buildings_a = &art.states[current_state].buildings;
        let buildings_b = easing.then_some(&art.states[next_state].buildings);
        draw_mesh(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.buildings,
            MeshTransform::Identity, buildings_a, buildings_b, light.mix, fog, Cull::Clockwise,
        );
        let fog_rgba = [fog[0], fog[1], fog[2], 1.0];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, view,
            6.0, -1.0, 20.0, 0.0, 24, 1.0, fog_rgba, fog_rgba, &art.fog,
            -mountain.time * 0.01, Cull::CounterClockwise,
        );
    }

    if stars > 0.0 {
        let darkness = cube_in_out(clamped_map(stars, 0.0, 0.6));
        if darkness > 0.0 {
            let keep = 1.0 - darkness;
            for pixel in pixels.iter_mut() {
                pixel[0] = (pixel[0] as f32 * keep) as u8;
                pixel[1] = (pixel[1] as f32 * keep) as u8;
                pixel[2] = (pixel[2] as f32 * keep) as u8;
                pixel[3] = 255;
            }
        }
        let star_view = ViewMap::Star { eye, rotation };
        let alpha = clamped_map(stars, 0.8, 1.0);
        let white = [alpha, alpha, alpha, alpha];
        let clear = [0.0; 4];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            18.0, -18.0, 20.0, 0.0, 24, 1.0, white, clear, &art.space, 0.0,
            Cull::CounterClockwise,
        );
        let star_fog = [2.0 / 255.0 * alpha, 9.0 / 255.0 * alpha, 21.0 / 255.0 * alpha, alpha];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            10.0, -18.0, 19.5, 0.0, 24, 1.0, star_fog, clear, &art.fog,
            -mountain.time * 0.01, Cull::CounterClockwise,
        );
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            16.0, -18.0, 19.0, 0.0, 24, 4.0, white, clear, &art.stars, 0.0,
            Cull::CounterClockwise,
        );
        let black = [0.0, 0.0, 0.0, alpha];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            5.0, -8.0, 18.5, 0.2, 80, 1.0, black, black, &art.stream, 0.0,
            Cull::CounterClockwise,
        );
        let stream_one = [
            0x92 as f32 / 255.0 * 0.5 * alpha,
            0x28 as f32 / 255.0 * 0.5 * alpha,
            0xe2 as f32 / 255.0 * 0.5 * alpha,
            0.5 * alpha,
        ];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            4.0, -6.0, 18.0, 1.0, 80, 1.0, stream_one, stream_one, &art.stream,
            mountain.time * 0.01, Cull::CounterClockwise,
        );
        let stream_two = [
            0x30 as f32 / 255.0 * 0.5 * alpha,
            0xff as f32 / 255.0 * 0.5 * alpha,
            0xff as f32 / 255.0 * 0.5 * alpha,
            0.5 * alpha,
        ];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, star_view,
            3.0, -4.0, 17.9, 1.4, 80, 1.0, stream_two, stream_two, &art.stream,
            mountain.time * 0.02, Cull::CounterClockwise,
        );
        draw_mesh(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.moon,
            MeshTransform::Identity, &art.lunar, None, 0.0, fog, Cull::Clockwise,
        );
        let bird = mountain.time * 0.2;
        draw_mesh(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.bird,
            MeshTransform::Bird(bird), &art.lunar, None, 0.0, fog, Cull::Clockwise,
        );
    }

    let (left, up) = billboard_axes(mountain.camera.rotation);
    for flake in &mountain.flakes {
        let alpha = flake.alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        draw_billboard(
            &mut *pixels, &mut *depth, width, height, &projection, view, &art.snow,
            flake.position, vec2(1.0, flake.size_y), vec2(flake.scale, flake.scale),
            [alpha, alpha, alpha, alpha], left, up,
        );
    }
    if stars > 0.0 {
        for particle in &mountain.lunar {
            let texture = if particle.star { &art.star } else { &art.snow };
            draw_billboard(
                &mut *pixels, &mut *depth, width, height, &projection, view, texture,
                particle.position, vec2(particle.size, particle.size), vec2(1.0, 1.0),
                particle.color, left, up,
            );
        }
    }
    let marker = &mountain.marker;
    if marker.alpha > 0.0 && !marker.is_disabled {
        let alpha = marker.alpha.clamp(0.0, 1.0);
        let position = marker.position + V3::UP * (marker.down * (1.0 - cube_out(marker.alpha)) * 0.25);
        let distance = (eye - marker.position).length();
        let scale = (1.0 + marker.wiggle.value() * 0.2) * (distance / 20.0);
        let frames = if marker.backpack { &art.runs[0] } else { &art.runs[1] };
        if !frames.is_empty() {
            let index = (marker.frame as usize).min(frames.len() - 1);
            let frame = &frames[index];
            let aspect = frame.height as f32 / frame.width.max(1) as f32;
            draw_billboard(
                &mut *pixels, &mut *depth, width, height, &projection, view, frame,
                position, vec2(1.0, aspect), vec2(scale, scale), [alpha, alpha, alpha, alpha],
                left, up,
            );
        }
    }
    if let Some(extra) = extra {
        let alpha = extra.alpha.clamp(0.0, 1.0);
        if alpha > 0.0 && extra.frame.width > 0 && extra.frame.height > 0 {
            let position = extra.position
                + V3::UP * (extra.hide_down * (1.0 - cube_out(alpha)) * 0.25);
            let distance = (eye - extra.position).length();
            let scale = extra.scale_factor * (distance / 20.0);
            draw_billboard(
                &mut *pixels,
                &mut *depth,
                width,
                height,
                &projection,
                view,
                extra.frame,
                position,
                vec2(1.0, extra.aspect),
                vec2(scale, scale),
                [alpha, alpha, alpha, alpha],
                left,
                up,
            );
        }
    }
    if stars < 1.0 {
        let amount = mountain.mist * 0.3;
        let near_fog = [amount, amount, amount, amount];
        draw_ring(
            &mut *pixels, &mut *depth, width, height, &projection, view,
            6.0, -4.0, 10.0, 0.0, 24, 1.0, near_fog, near_fog, &art.fog,
            -mountain.time * 0.01, Cull::Clockwise,
        );
    }

    blur_and_composite(pixels, width, height, blur_a, blur_b);
}

#[derive(Clone, Copy)]
pub(super) struct Frustum {
    eye: V3,
    rotation: Rotation,
    forward: V3,
    range: f32,
    x_scale: f32,
    y_scale: f32,
}

impl Frustum {
    pub(super) fn new(camera: Camera, range: f32) -> Self {
        let y_scale = 1.0 / (SNOW_FOV * 0.5).tan();
        let x_scale = y_scale / (16.0 / 9.0);
        Self { eye: camera.eye, rotation: camera.rotation, forward: camera.rotation.forward(), range, x_scale, y_scale }
    }

    fn contains(&self, point: V3) -> bool {
        let view = self.rotation.inverse_rotate(point - self.eye);
        if view.2 > -0.1 || view.2 < -self.range {
            return false;
        }
        let w = -view.2;
        (view.0 * self.x_scale).abs() <= w && (view.1 * self.y_scale).abs() <= w
    }
}

pub(super) struct Drift {
    stretch: f32,
    speed_addition: f32,
    force_float: f32,
    star_ease: f32,
}

impl Drift {
    pub(super) fn new(light: &Light) -> Self {
        let star_ease = light.stars;
        let force_float = clamped_map(star_ease, 0.95, 1.0);
        let (stretch, speed_addition) = if light.next == 3 {
            let stretch = clamped_map(star_ease, 0.0, 0.25) * 50.0;
            (stretch, stretch * 4.0)
        } else {
            let stretch = clamped_map(star_ease, 0.25, 1.0) * 50.0;
            (stretch, -stretch * 4.0)
        };
        Self { stretch, speed_addition, force_float, star_ease }
    }
}

pub(super) struct Flake {
    position: V3,
    float: Vec2,
    percent: f32,
    duration: f32,
    speed: f32,
    size: f32,
    scale: f32,
    size_y: f32,
    alpha: f32,
}

impl Flake {
    /// A particle that has not had its first `Update` yet. Snow3D's constructor
    /// leaves its billboards white, while the menu mountain starts them hidden.
    pub(super) fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    pub(super) fn new(random: &mut Random, view: Frustum) -> Self {
        let mut flake = Self {
            position: V3(0.0, 0.0, 0.0),
            float: Vec2::ZERO,
            percent: 0.0,
            duration: 1.0,
            speed: 1.0,
            size: 1.0,
            scale: 0.0,
            size_y: 1.0,
            alpha: 0.0,
        };
        let percent = random.next_f32();
        flake.reset(view, percent, random);
        flake.reset_position(view, random);
        flake
    }

    fn reset(&mut self, view: Frustum, percent: f32, random: &mut Random) {
        let multiplier = view.range / 30.0;
        self.speed = random.range_f32(1.0, 6.0) * multiplier;
        self.percent = percent;
        self.duration = random.range_f32(1.0, 5.0);
        let float = vec2(random.range_f32(-1.0, 1.0), random.range_f32(-1.0, 1.0));
        self.float = crate::runtime::calc::safe_normalize(float) * 0.25;
        self.scale = 0.05 * multiplier;
    }

    fn reset_position(&mut self, view: Frustum, random: &mut Random) {
        let range = view.range;
        self.position = view.eye
            + view.forward * (range * 0.5)
            + V3(
                random.range_f32(-range, range),
                random.range_f32(-range, range),
                random.range_f32(-range, range),
            );
    }

    fn in_view(&self, view: Frustum) -> bool {
        self.position.1 > 0.0 && view.contains(self.position)
    }

    pub(super) fn tick(&mut self, view: Frustum, last_view: Frustum, drift: &Drift, random: &mut Random) {
        if self.percent > 1.0 || !self.in_view(view) {
            self.reset_position(view, random);
            let mut tries = 0;
            while !self.in_view(view) && tries < 10 {
                tries += 1;
                self.reset_position(view, random);
            }
            if !self.in_view(view) {
                self.alpha = 0.0;
                return;
            }
            let percent = if last_view.contains(self.position) { 0.0 } else { random.next_f32() };
            self.reset(view, percent, random);
        }
        self.percent += DELTA / self.duration;
        let mut alpha = yoyo(self.percent);
        if drift.force_float > 0.0 {
            alpha *= drift.force_float;
        } else if drift.star_ease > 0.0 {
            alpha *= 1.0 - drift.star_ease;
        }
        self.alpha = alpha.clamp(0.0, 1.0);
        self.size_y = self.size + drift.stretch * (1.0 - drift.force_float);
        self.position.1 -= (self.speed + drift.speed_addition) * (1.0 - drift.force_float) * DELTA;
        self.position.0 += self.float.x * DELTA;
        self.position.2 += self.float.y * DELTA;
    }
}

pub(super) struct Lunar {
    position: V3,
    center: V3,
    size: f32,
    distance: f32,
    rotation: f32,
    y_off: f32,
    speed: f32,
    group: u8,
    star: bool,
    color: [f32; 4],
}

impl Lunar {
    pub(super) fn new(random: &mut Random, index: usize) -> Self {
        let (group, star, first, second): (u8, bool, [u8; 3], [u8; 3]) = match index {
            0..=19 => (0, true, [0x53, 0xf3, 0xdd], [0x53, 0xc9, 0xf3]),
            20..=49 => (0, false, [0x53, 0xf3, 0xdd], [0x53, 0xc9, 0xf3]),
            50..=69 => (1, true, [0xab, 0x6f, 0xfa], [0xfa, 0x70, 0xea]),
            _ => (1, false, [0xab, 0x6f, 0xfa], [0xfa, 0x70, 0xea]),
        };
        let chosen = if random.below(2) == 0 { first } else { second };
        let color = [
            chosen[0] as f32 / 255.0,
            chosen[1] as f32 / 255.0,
            chosen[2] as f32 / 255.0,
            1.0,
        ];
        let size_factor = if star { 1.0 } else { 0.3 };
        let size = random.range_f32(0.05, 0.15) * size_factor;
        let distance = random.range_f32(1.8, 1.9);
        let rotation = random.next_f32() * TAU;
        let y_off = random.range_f32(-0.1, 0.1);
        let speed = random.range_f32(0.8, 1.2);
        let center = V3(0.0, 31.0, 0.0);
        let mut particle = Self {
            position: center,
            center,
            size,
            distance,
            rotation,
            y_off,
            speed,
            group,
            star,
            color,
        };
        particle.update_position();
        particle
    }

    fn update_position(&mut self) {
        let offset = V3(
            self.rotation.cos() * self.distance,
            (self.rotation * 3.0).sin() * 0.25 + self.y_off,
            self.rotation.sin() * self.distance,
        );
        let offset = if self.group == 0 {
            let (sin, cos) = 0.4_f32.sin_cos();
            offset.rotate_z((sin, cos))
        } else {
            let (sin, cos) = 0.8_f32.sin_cos();
            let offset = offset.rotate_z((sin, cos));
            let (sin, cos) = 0.4_f32.sin_cos();
            offset.rotate_x((sin, cos))
        };
        self.position = self.center + offset;
    }

    pub(super) fn tick(&mut self) {
        self.rotation += DELTA * 0.4 * self.speed;
        self.update_position();
    }
}

pub(super) struct Marker {
    pub(super) position: V3,
    pub(super) shown: bool,
    pub(super) is_disabled: bool,
    pub(super) alpha: f32,
    down: f32,
    backpack: bool,
    frame: f32,
    frame_speed: f32,
    wiggle: Wiggler,
}

impl Marker {
    pub(super) fn new() -> Self {
        Self {
            position: V3(0.0, 0.0, 0.0),
            shown: false,
            is_disabled: false,
            alpha: 0.0,
            down: -1.0,
            backpack: true,
            frame: 0.0,
            frame_speed: 8.0,
            wiggle: Wiggler::new(0.5, 3.0),
        }
    }

    pub(super) fn hide(&mut self, down: f32) {
        self.shown = false;
        self.down = down;
    }

    pub(super) fn show(&mut self, area: usize, cursor: V3) {
        self.shown = true;
        self.down = -1.0;
        self.backpack = area < 7;
        self.frame = 0.0;
        self.frame_speed = 8.0;
        self.position = cursor;
    }

    pub(super) fn wiggle(&mut self) {
        self.wiggle.start();
    }

    pub(super) fn tick(&mut self) {
        self.frame += DELTA * self.frame_speed;
        if self.frame >= 10.0 {
            self.frame -= 10.0;
        }
        let target = if self.shown { 1.0 } else { 0.0 };
        let step = DELTA * 4.0;
        self.alpha = if self.alpha > target {
            (self.alpha - step).max(target)
        } else {
            (self.alpha + step).min(target)
        };
        self.wiggle.update();
    }
}
