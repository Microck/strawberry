//! Overworld camera, weather and the running chapter marker.
//! The menu advances these on its own fixed clock, including while hidden.

mod assets;
mod fall;
mod render;

pub use fall::FallScene;

use std::cell::RefCell;
use std::f32::consts::TAU;

use crate::menu::{Canvas, Console, Snowfall, approach, flag, lerp, sine_out};
use crate::player::{Vec2, vec2};
use crate::runtime::{DELTA, Random, calc};
use crate::sides::Snow;
use crate::settings::{Key, PadButton};

use render::{Drift, Flake, Frustum, Lunar, Marker};

pub(crate) use assets::Art;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V3(f32, f32, f32);

impl std::ops::Add for V3 {
    type Output = Self;
    fn add(self, b: Self) -> Self { Self(self.0 + b.0, self.1 + b.1, self.2 + b.2) }
}

impl std::ops::Sub for V3 {
    type Output = Self;
    fn sub(self, b: Self) -> Self { Self(self.0 - b.0, self.1 - b.1, self.2 - b.2) }
}

impl std::ops::Mul<f32> for V3 {
    type Output = Self;
    fn mul(self, k: f32) -> Self { Self(self.0 * k, self.1 * k, self.2 * k) }
}

impl V3 {
    const UP: Self = Self(0.0, 1.0, 0.0);

    fn dot(self, b: Self) -> f32 { self.0 * b.0 + self.1 * b.1 + self.2 * b.2 }
    fn cross(self, b: Self) -> Self {
        Self(self.1 * b.2 - self.2 * b.1, self.2 * b.0 - self.0 * b.2, self.0 * b.1 - self.1 * b.0)
    }
    fn length(self) -> f32 { self.dot(self).sqrt() }
    fn unit(self) -> Self { self * self.length().recip() }
    fn xz(self) -> Vec2 { vec2(self.0, self.2) }
    fn angle(self) -> f32 { calc::angle(self.xz()) }
    fn polar(angle: f32, radius: f32, y: f32) -> Self {
        let v = calc::angle_to_vector(angle, radius);
        Self(v.x, y, v.y)
    }
    fn arc(self, end: Self, t: f32) -> Self {
        let angle = calc::angle_lerp(self.angle(), end.angle(), t);
        let radius = self.xz().length();
        Self::polar(angle, radius + (end.xz().length() - radius) * t, self.1 + (end.1 - self.1) * t)
    }
    fn rotate_x(self, (s, c): (f32, f32)) -> Self {
        Self(self.0, self.1 * c - self.2 * s, self.1 * s + self.2 * c)
    }
    fn rotate_y(self, (s, c): (f32, f32)) -> Self {
        Self(self.0 * c + self.2 * s, self.1, -self.0 * s + self.2 * c)
    }
    fn rotate_z(self, (s, c): (f32, f32)) -> Self {
        Self(self.0 * c - self.1 * s, self.0 * s + self.1 * c, self.2)
    }
}

/// Camera orientation in world space, the conjugate of XNA's view rotation.
#[derive(Clone, Copy, Debug)]
struct Rotation(V3, f32);

impl Rotation {
    fn facing(direction: V3) -> Self {
        let (y, cy) = (0.5 * (-direction.0).atan2(-direction.2)).sin_cos();
        let (x, cx) = (0.5 * direction.1.atan2(direction.xz().length())).sin_cos();
        Self(V3(cy * x, y * cx, -y * x), cy * cx)
    }

    fn slerp(self, end: Self, t: f32) -> Self {
        let dot = self.0.dot(end.0) + self.1 * end.1;
        let (a, b) = if dot.abs() > 0.999999 {
            (1.0 - t, t)
        } else {
            let angle = dot.abs().acos();
            let scale = angle.sin().recip();
            (((1.0 - t) * angle).sin() * scale, (t * angle).sin() * scale)
        };
        let b = b.copysign(dot);
        Self(self.0 * a + end.0 * b, self.1 * a + end.1 * b)
    }

    fn rotate(self, v: V3) -> V3 {
        let cross = self.0.cross(v) * 2.0;
        v + cross * self.1 + self.0.cross(cross)
    }

    /// Maps a world-space direction into camera space.
    fn inverse_rotate(self, v: V3) -> V3 {
        let q = self.0 * -1.0;
        let cross = q.cross(v) * 2.0;
        v + cross * self.1 + q.cross(cross)
    }

    fn forward(self) -> V3 { self.rotate(V3(0.0, 0.0, -1.0)) }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Camera {
    eye: V3,
    target: V3,
    rotation: Rotation,
}

const CENTRE: V3 = V3(0.0, 7.0, 0.0);

impl Camera {
    fn new(eye: V3, target: V3) -> Self {
        Self { eye, target, rotation: Rotation::facing(target - eye) }
    }

    fn title() -> Self { Self::new(V3(0.0, 12.0, 24.0), CENTRE) }
}

struct Travel {
    from: Camera,
    to: Camera,
    turn: f32,
    duration: f32,
    progress: f32,
}

impl Travel {
    fn new(mut from: Camera, to: Camera, duration: Option<f32>, near: bool) -> Self {
        if near {
            from.target = from.eye + (from.target - from.eye).unit() * 0.5;
        }
        let duration = duration.unwrap_or_else(|| {
            let angle = calc::angle_diff((from.target - from.eye).angle(), (to.target - to.eye).angle());
            let travel = (from.eye - to.eye).length().sqrt() / 3.0;
            ((angle.abs() * 0.5).max(travel) * 0.7).clamp(0.3, 1.1)
        });
        // The short turn can point away from the mountain halfway through.
        // Compare both midpoints, as MountainRenderer.EaseCamera does.
        let start = from.rotation.forward().angle();
        let short = calc::angle_diff(start, to.rotation.forward().angle());
        let long = if short == 0.0 { 0.0 } else { short - TAU.copysign(short) };
        let mid = from.eye.arc(to.eye, 0.5);
        let distance = |turn| (mid + V3::polar(start + turn * 0.5, 1.0, 0.0)).length();
        let turn = if distance(short) < distance(long) { short } else { long };
        Self { from, to, turn, duration, progress: 0.0 }
    }

    fn advance(&mut self) -> Camera {
        approach(&mut self.progress, 1.0, DELTA / self.duration);
        if self.progress == 1.0 { return self.to; }
        let t = sine_out(self.progress);
        let a = self.from.rotation.forward();
        let b = self.to.rotation.forward();
        let radius = a.xz().length();
        let direction = V3::polar(a.angle() + self.turn * t,
            radius + (b.xz().length() - radius) * t, a.1 + (b.1 - a.1) * t);
        Camera {
            eye: self.from.eye.arc(self.to.eye, t),
            target: self.from.target.arc(self.to.target, t),
            rotation: Rotation::facing(direction),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Orbit {
    Main,
    Moon,
    Still,
}

struct Light {
    current: usize,
    next: usize,
    target: usize,
    mix: f32,
    stars: f32,
    last: Rotation,
}

impl Light {
    fn new(state: usize, last: Rotation) -> Self {
        Self { current: state, next: state, target: state, mix: 1.0, stars: flag(state == 3), last }
    }

    fn advance(&mut self) {
        if self.current != self.next {
            let speed = if self.next == self.target { 1.0 } else { 4.0 };
            approach(&mut self.mix, 1.0, DELTA * speed);
            if self.mix == 1.0 { self.current = self.next; }
        } else if self.next != self.target {
            self.next = self.target;
            self.mix = 0.0;
        }
        let entering = self.next == 3;
        approach(&mut self.stars, flag(entering), DELTA * if entering { 1.5 } else { 1.0 });
    }

    fn rotation(&self, current: Rotation) -> Rotation {
        if self.next == 3 && self.current != 3 && self.stars < 0.5
            || self.next != 3 && self.current == 3 && self.stars > 0.5
        {
            self.last
        } else {
            current
        }
    }
}

pub(crate) struct Mountain {
    camera: Camera,
    /// The camera before the last tick, if someone draws between ticks.
    marked: Option<Camera>,
    untilted: Camera,
    journal: Option<Camera>,
    travel: Option<Travel>,
    orbit: Orbit,
    angle: f32,
    offset: Vec2,
    area: Option<usize>,
    light: Light,
    door: f32,
    mist: f32,
    time: f32,
    marker: Marker,
    random: Random,
    flakes: Vec<Flake>,
    last_view: Frustum,
    lunar: Vec<Lunar>,
    foreground: Snowfall,
    particle_alpha: f32,
    scratch: RefCell<render::Scratch>,
}

const CALM: Snow = Snow::CALM;

impl Mountain {
    pub(crate) fn new() -> Self {
        let camera = Camera::title();
        let mut random = Random::new(0);
        let foreground = Snowfall::new(CALM, Random::new(random.next()));
        let last_view = Frustum::new(camera, 20.0);
        let flakes = (0..400).map(|_| Flake::new(&mut random, last_view)).collect();
        let lunar = (0..100).map(|index| Lunar::new(&mut random, index)).collect();
        Self {
            camera, marked: None, untilted: camera, travel: None, journal: None, orbit: Orbit::Still,
            angle: 0.0, offset: Vec2::ZERO, area: None, light: Light::new(0, camera.rotation),
            door: 0.0, mist: 0.0, time: 0.0, marker: Marker::new(),
            random, flakes, last_view, lunar, foreground, particle_alpha: 1.0,
            scratch: RefCell::new(render::Scratch::new()),
        }
    }

    pub(crate) fn mark_motion(&mut self) {
        self.marked = Some(self.camera);
    }

    /// Takes the camera `alpha` of the way from the mark to where it is, and
    /// returns where that is. A cut to another view stays one.
    pub(crate) fn go_between(&mut self, alpha: f32) -> Camera {
        /// Further than the camera flies in a tick, in the mountain's units.
        const CUT: f32 = 2.0;
        let now = self.camera;
        if let Some(before) = self.marked
            && alpha < 1.0
        {
            let way = now.eye - before.eye;
            if way.0.abs().max(way.1.abs()).max(way.2.abs()) < CUT {
                self.camera = Camera {
                    eye: before.eye + way * alpha,
                    target: before.target + (now.target - before.target) * alpha,
                    rotation: before.rotation.slerp(now.rotation, alpha),
                };
            }
        }
        now
    }

    pub(crate) fn put_back(&mut self, camera: Camera) {
        self.camera = camera;
    }

    /// Keeps the runner off the map until it is loaded again.
    pub(crate) fn hide_marker(&mut self) {
        self.marker.is_disabled = true;
    }

    pub(crate) fn main(&mut self, fresh: bool) {
        if fresh {
            self.marker.is_disabled = false;
            self.camera = Camera::new(V3(0.0, 6.0, 12.0), CENTRE);
            self.light = Light::new(0, self.camera.rotation);
            self.area = None;
        }
        if self.orbit != Orbit::Main || fresh {
            self.orbit = Orbit::Main;
            self.travel = None;
            self.angle = self.camera.eye.angle();
            self.light.target = 0;
            self.light.last = self.camera.rotation;
            self.marker.hide(-1.0);
        }
    }

    pub(crate) fn title(&mut self) {
        let V3(x, _, z) = self.camera.eye;
        let eye = CENTRE + V3(x, 2.0, z).unit() * 20.0;
        self.area = None;
        self.orbit = Orbit::Still;
        self.travel = Some(Travel::new(self.camera, Camera::new(eye, self.camera.target), Some(2.0), false));
    }

    pub(crate) fn snap_title(&mut self) {
        self.travel = None;
        self.area = None;
        self.untilted = Camera::title();
        self.camera = self.untilted;
    }

    fn ease(&mut self, to: Camera, duration: Option<f32>, orbit: Orbit) -> f32 {
        self.offset = Vec2::ZERO;
        self.orbit = orbit;
        let travel = Travel::new(self.camera, to, duration, true);
        let duration = travel.duration;
        self.travel = Some(travel);
        duration
    }

    pub(crate) fn idle(&mut self, art: &Art, area: usize) -> f32 {
        if self.area != Some(area) { self.marker.hide(-1.0); }
        self.area = Some(area);
        self.light.target = art.views[area].state;
        self.light.last = self.camera.rotation;
        let orbit = if area == 10 { Orbit::Moon } else { Orbit::Still };
        self.ease(art.views[area].idle, None, orbit)
    }

    pub(crate) fn select(&mut self, art: &Art, area: usize, returning: bool) {
        let view = art.views[area];
        self.area = Some(area);
        if returning {
            self.marker.is_disabled = false;
            self.camera = view.zoom;
            self.light = Light::new(view.state, self.camera.rotation);
            self.marker.show(area, view.cursor);
            self.marker.alpha = 1.0;
        }
        self.ease(view.select, returning.then_some(1.0), Orbit::Still);
    }

    pub(crate) fn zoom(&mut self, art: &Art, area: usize) {
        self.marker.hide(1.0);
        self.ease(art.views[area].zoom, Some(1.0), Orbit::Still);
    }

    pub(crate) fn journal(&mut self, opening: bool) {
        if opening {
            self.journal = Some(self.untilted);
            let mut end = self.untilted;
            end.eye = end.eye - end.rotation.forward();
            self.ease(end, Some(2.0), Orbit::Still);
        } else if let Some(start) = self.journal.take() {
            self.ease(start, Some(0.4), Orbit::Still);
        }
    }

    fn aim(&mut self, console: &Console) {
        use PadButton::*;
        let axis = |key, button| flag(console.held(key, button));
        let aim = vec2(
            axis(Key::A, RightThumbstickLeft) - axis(Key::D, RightThumbstickRight),
            axis(Key::W, RightThumbstickUp) - axis(Key::S, RightThumbstickDown),
        );
        let target = if self.journal.is_some() { Vec2::ZERO } else { aim * (0.8 / aim.length().max(1.0)) };
        self.offset = lerp(self.offset, target, 1.0 - 0.01_f32.powf(DELTA));
        if self.orbit != Orbit::Main {
            match self.area {
                Some(8) => self.offset.y = self.offset.y.max(0.0),
                Some(7) => self.offset.x = self.offset.x.clamp(-0.4, 0.4),
                _ => {}
            }
        }
    }

    fn move_camera(&mut self, art: &Art) {
        if let Some(travel) = &mut self.travel {
            self.untilted = travel.advance();
            if travel.progress == 1.0 {
                self.angle = self.untilted.eye.angle();
                self.travel = None;
                if let Some(area) = self.area && !self.marker.shown {
                    self.marker.show(area, art.views[area].cursor);
                    self.marker.wiggle();
                }
            }
        } else if self.orbit != Orbit::Still {
            self.angle -= DELTA * 0.1;
            let (eye, target) = if self.orbit == Orbit::Moon {
                let moon = art.views[10].idle;
                let radius = (moon.eye - moon.target).xz().length();
                let eye = moon.target + V3::polar(self.angle, radius, moon.eye.1 - moon.target.1);
                (eye, moon.target + V3(-self.offset.x * 2.0, self.offset.y * 2.0, 0.0))
            } else {
                (V3::polar(self.angle, 15.0, 3.0), CENTRE + V3::UP * self.offset.y)
            };
            let eye = self.camera.eye + (eye - self.camera.eye) * (1.0 - 0.1_f32.powf(DELTA));
            let rotation = self.camera.rotation.slerp(Rotation::facing(target - eye), DELTA * 4.0);
            self.untilted = Camera { eye, target, rotation };
        }
        self.camera = self.untilted;
        if self.orbit == Orbit::Still && self.offset != Vec2::ZERO {
            let d = self.camera.rotation.rotate(V3(-self.offset.x * 0.25, self.offset.y * 0.25, -1.0));
            self.camera = Camera::new(self.camera.eye, self.camera.eye + d);
        }
    }

    pub(crate) fn tick(&mut self, art: &Art, console: &Console, in_chapter: bool, snow_target: f32, snow_duration: f32) {
        self.time += DELTA;
        self.light.advance();
        self.aim(console);
        self.move_camera(art);
        let core = self.area == Some(9) && self.orbit != Orbit::Main;
        approach(&mut self.door, flag(core), DELTA);
        let rotating = self.orbit == Orbit::Main;
        approach(&mut self.mist, flag(rotating), DELTA * if rotating { 1.0 } else { 4.0 });
        if let Some(id) = self.area && self.travel.is_none() && !rotating {
            self.marker.position = art.views[id].cursor + V3::UP * ((self.time * 2.0).sin() * 0.02);
        }
        let range = match (in_chapter, self.area) {
            (true, Some(0 | 2 | 8)) => 3.0,
            (true, Some(1)) => 12.0,
            _ => 20.0,
        };
        let view = Frustum::new(self.camera, range);
        if (self.time % 0.05) < DELTA { self.last_view = view; }
        let drift = Drift::new(&self.light);
        for flake in &mut self.flakes {
            flake.tick(view, self.last_view, &drift, &mut self.random);
        }
        for particle in &mut self.lunar {
            particle.tick();
        }
        self.marker.tick();
        self.foreground.update(CALM);
        approach(&mut self.particle_alpha, snow_target, DELTA / snow_duration.max(DELTA));
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas<'_>) {
        render::draw(self, &canvas.art.mountain, &mut canvas.image, None);
        canvas.vignette();
    }

    pub(crate) fn snow(&self) -> &Snowfall {
        &self.foreground
    }

    /// Goes on with the snow of the scene before the map.
    pub(crate) fn follow_snow(&mut self, snow: Snowfall) {
        self.foreground = snow;
        self.particle_alpha = 1.0;
    }

    pub(crate) fn draw_snow(&self, canvas: &mut Canvas<'_>) {
        self.foreground.draw(canvas, canvas.art.snow_art(), self.particle_alpha);
    }

    #[cfg(test)]
    pub(crate) fn test_camera_eye(&self) -> (f32, f32, f32) {
        (self.camera.eye.0, self.camera.eye.1, self.camera.eye.2)
    }

    #[cfg(test)]
    pub(crate) fn test_area(&self) -> Option<usize> {
        self.area
    }

    #[cfg(test)]
    pub(crate) fn test_door(&self) -> f32 {
        self.door
    }

    #[cfg(test)]
    pub(crate) fn test_orbit_main(&self) -> bool {
        self.orbit == Orbit::Main
    }
}

#[cfg(test)]
mod tests {
    use super::assets::{self, Mesh};
    use super::render::{self, Cull, Projected, Projection, Vertex, clip_near, core_wall_offset, raster_triangle};
    use super::*;
    use crate::atlas::{AtlasFormat, Image};
    use crate::menu::{Console, open_atlas};
    use crate::runtime::Content;
    use crate::save::CHAPTERS;
    use crate::settings::{self, Settings};
    use std::f32::consts::{PI, TAU};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "strawberry-mountain-{name}-{}-{unique}",
                std::process::id()
            ));
            assert!(!root.exists(), "test folder already exists: {root:?}");
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn dummy_art() -> Art {
        let image = || Image { width: 0, height: 0, rgba: Vec::new() };
        let mesh = || Mesh { positions: Vec::new(), faces: Vec::new() };
        let state = || assets::State { terrain: image(), buildings: image(), sky: image() };
        let view = |state: usize| {
            let idle = Camera::new(V3(0.0, 7.0, 12.0), CENTRE);
            let select = Camera::new(V3(0.0, 6.0, 10.0), CENTRE);
            let zoom = Camera::new(V3(0.0, 5.0, 8.0), CENTRE);
            assets::View { state, idle, select, zoom, cursor: V3(0.0, 7.0, 0.0) }
        };
        Art {
            views: (0..CHAPTERS.len()).map(|i| view(if i == 10 { 3 } else { 0 })).collect(),
            states: [state(), state(), state()],
            terrain: mesh(),
            buildings: mesh(),
            wall: mesh(),
            moon: mesh(),
            bird: mesh(),
            lunar: image(),
            fog: image(),
            space: image(),
            stars: image(),
            stream: image(),
            snow: image(),
            star: image(),
            runs: [Vec::new(), Vec::new()],
        }
    }

    fn dummy_console() -> Console {
        let settings = Settings::new(settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        });
        Console::new(settings, None)
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_f32(out: &mut Vec<u8>, value: f32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_name(out: &mut Vec<u8>, name: &str) {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
    }

    fn mesh_stream(meshes: &[(&str, &[(f32, f32, f32)], &[(f32, f32)], &[(u32, u32)])]) -> Vec<u8> {
        let mut out = Vec::new();
        put_u32(&mut out, meshes.len() as u32);
        for (name, positions, uvs, indices) in meshes {
            put_name(&mut out, name);
            put_u32(&mut out, positions.len() as u32);
            for &(x, y, z) in *positions {
                put_f32(&mut out, x);
                put_f32(&mut out, y);
                put_f32(&mut out, z);
            }
            put_u32(&mut out, uvs.len() as u32);
            for &(u, v) in *uvs {
                put_f32(&mut out, u);
                put_f32(&mut out, v);
            }
            put_u32(&mut out, indices.len() as u32);
            for &(position, uv) in *indices {
                put_u32(&mut out, position);
                put_u32(&mut out, uv);
            }
        }
        out
    }

    #[test]
    fn the_camera_flies_between_ticks_but_not_across_a_cut() {
        let mut mountain = Mountain::new();
        let before = mountain.camera;
        mountain.mark_motion();
        mountain.camera.eye = before.eye + V3(1.0, 0.0, -0.5);
        let now = mountain.camera;
        for (alpha, eye) in [
            (0.0, before.eye),
            (0.5, before.eye + V3(0.5, 0.0, -0.25)),
            (1.0, now.eye),
        ] {
            let kept = mountain.go_between(alpha);
            assert_eq!(mountain.camera.eye, eye, "at {alpha}");
            mountain.put_back(kept);
            assert_eq!(mountain.camera.eye, now.eye);
        }
        mountain.camera.eye = before.eye + V3(30.0, 0.0, 0.0);
        mountain.go_between(0.5);
        assert_eq!(mountain.camera.eye, before.eye + V3(30.0, 0.0, 0.0));
    }

    #[test]
    fn packed_mesh_decode_flips_v_and_ignores_trailing_bytes() {
        let positions = [(0.0f32, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)];
        let uvs = [(0.25f32, 0.75f32), (0.5, 0.25), (1.0, 0.0)];
        let indices = [(1u32, 1u32), (2, 2), (3, 3)];
        let mut bytes = mesh_stream(&[("triangle", &positions, &uvs, &indices)]);
        bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef, 0x00, 0x11, 0x22]);
        let mesh = Mesh::decode(&bytes).unwrap();
        assert_eq!(mesh.positions.len(), 3);
        assert_eq!(mesh.faces.len(), 1);
        assert_eq!(mesh.faces[0][0], (0, vec2(0.25, 0.25)));
        assert_eq!(mesh.faces[0][1], (1, vec2(0.5, 0.75)));
        assert_eq!(mesh.faces[0][2], (2, vec2(1.0, 1.0)));
    }

    #[test]
    fn packed_mesh_decode_accumulates_meshes_and_rejects_bad_indices() {
        let first_positions = [(0.0f32, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)];
        let second_positions = [(2.0f32, 0.0, 0.0), (3.0, 0.0, 0.0), (2.0, 1.0, 0.0)];
        let uvs = [(0.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0)];
        let first_indices = [(1u32, 1u32), (2, 2), (3, 3)];
        let second_indices = [(4u32, 1u32), (5, 2), (6, 3)];
        let bytes = mesh_stream(&[
            ("one", &first_positions, &uvs, &first_indices),
            ("two", &second_positions, &uvs, &second_indices),
        ]);
        let mesh = Mesh::decode(&bytes).unwrap();
        assert_eq!(mesh.positions.len(), 6);
        assert_eq!(mesh.faces.len(), 2);
        assert_eq!(mesh.faces[1][0].0, 3);
        assert_eq!(mesh.positions[mesh.faces[1][0].0], V3(2.0, 0.0, 0.0));

        for bad in [
            vec![(0u32, 1u32), (2, 2), (3, 3)],
            vec![(1u32, 0u32), (2, 2), (3, 3)],
            vec![(1u32, 1u32), (4, 2), (3, 3)],
            vec![(1u32, 1u32), (2, 4), (3, 3)],
            vec![(1u32, 1u32), (2, 2)],
        ] {
            let bytes = mesh_stream(&[("bad", &first_positions, &uvs, &bad)]);
            assert!(Mesh::decode(&bytes).is_err(), "{bad:?}");
        }
        let empty = mesh_stream(&[]);
        assert!(Mesh::decode(&empty).is_err());
    }

    fn area_xml(id: usize, state: usize) -> String {
        format!(
            "<Area id=\"{id}\" state=\"{state}\"><Idle position=\"1,2,3\" target=\"4,5,6\"/><Select position=\"2,2,3\" target=\"4,5,6\"/><Zoom position=\"3,2,3\" target=\"4,5,6\"/><Cursor position=\"0,1,0\"/></Area>"
        )
    }

    #[test]
    fn area_views_parse_all_states_and_reject_invalid_entries() {
        let folder = TestFolder::new("views");
        let states = [0usize, 0, 0, 1, 2, 2, 0, 1, 0, 2, 3];
        let mut xml = String::from("<Views>");
        for (id, state) in states.into_iter().enumerate() {
            xml.push_str(&area_xml(id, state));
        }
        xml.push_str("</Views>");
        let path = folder.0.join("AreaViews.xml");
        fs::write(&path, &xml).unwrap();
        let views = assets::views(&folder.0).unwrap();
        assert_eq!(views.len(), CHAPTERS.len());
        assert_eq!(views.iter().map(|view| view.state).collect::<Vec<_>>(), states.to_vec());
        assert_eq!(views[0].idle.eye, V3(1.0, 2.0, 3.0));
        assert_eq!(views[0].cursor, V3(0.0, 1.0, 0.0));

        let invalid = [
            xml.replace("state=\"3\"", "state=\"4\""),
            xml.replace("id=\"10\"", "id=\"9\""),
            xml.replace("id=\"10\"", "id=\"11\""),
            xml.replace("position=\"1,2,3\" target=\"4,5,6\"", "position=\"1,2,3\" target=\"1,2,3\""),
            xml.replace("position=\"1,2,3\"", "position=\"1,2\""),
        ];
        for case in invalid {
            fs::write(&path, case).unwrap();
            assert!(assets::views(&folder.0).is_err());
        }
    }

    #[test]
    fn near_plane_clipping_interpolates_attributes() {
        let vertex = |z: f32, uv: Vec2, model: V3, color: [f32; 4]| Vertex {
            view: V3(0.0, 0.0, z),
            uv,
            model,
            color,
        };
        let input = [
            vertex(-1.0, vec2(0.0, 0.0), V3(1.0, 0.0, 0.0), [1.0, 0.0, 0.0, 1.0]),
            vertex(0.0, vec2(1.0, 0.0), V3(3.0, 0.0, 0.0), [0.0, 1.0, 0.0, 1.0]),
            vertex(-2.0, vec2(0.0, 1.0), V3(1.0, 2.0, 0.0), [0.0, 0.0, 1.0, 1.0]),
        ];
        let (clipped, count) = clip_near(input);
        assert_eq!(count, 4);
        assert_eq!(clipped[0].view, input[0].view);
        assert!((clipped[1].view.2 + 0.25).abs() < 1e-6);
        assert!((clipped[2].view.2 + 0.25).abs() < 1e-6);
        assert_eq!(clipped[3].view, input[2].view);
        assert!((clipped[1].uv.x - 0.75).abs() < 1e-6);
        assert!((clipped[1].uv.y).abs() < 1e-6);
        assert!((clipped[1].model.0 - 2.5).abs() < 1e-6);
        assert!((clipped[1].color[0] - 0.25).abs() < 1e-6);
        assert!((clipped[2].uv.x - 0.875).abs() < 1e-6);
        assert!((clipped[2].uv.y - 0.125).abs() < 1e-6);
        assert!((clipped[2].model.0 - 2.75).abs() < 1e-6);
        assert!((clipped[2].model.1 - 0.25).abs() < 1e-6);

        let inside = [
            vertex(-1.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
            vertex(-2.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
            vertex(-3.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
        ];
        assert_eq!(clip_near(inside).1, 3);
        let outside = [
            vertex(1.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
            vertex(2.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
            vertex(3.0, Vec2::ZERO, V3(0.0, 0.0, 0.0), [1.0; 4]),
        ];
        assert_eq!(clip_near(outside).1, 0);
    }

    #[test]
    fn perspective_maps_fov_near_and_far_depth() {
        let projection = Projection::new(PI / 4.0, 16.0 / 9.0, 0.25, 50.0, 960, 540);
        let (x, y, z) = projection.project_point(V3(0.0, 0.0, -0.25)).unwrap();
        assert!((x - 480.0).abs() < 1e-4);
        assert!((y - 270.0).abs() < 1e-4);
        assert!(z.abs() < 1e-6);
        let (_, _, far) = projection.project_point(V3(0.0, 0.0, -50.0)).unwrap();
        assert!((far - 1.0).abs() < 1e-5);
        let y_scale = 1.0 / (PI / 8.0).tan();
        let x_scale = y_scale / (16.0 / 9.0);
        let (x, y, z) = projection.project_point(V3(1.0, 1.0, -1.0)).unwrap();
        assert!((x - (x_scale * 0.5 + 0.5) * 960.0).abs() < 1e-3);
        assert!((y - (0.5 - y_scale * 0.5) * 540.0).abs() < 1e-3);
        assert!(z > 0.0 && z < 1.0);
        assert!(projection.project_point(V3(0.0, 0.0, 0.0)).is_none());
        assert!(projection.project_point(V3(0.0, 0.0, 1.0)).is_none());
    }

    #[test]
    fn raster_depth_keeps_the_nearest_and_accepts_equal_depth() {
        let mut pixels = [[0u8; 4]; 16];
        let mut depth = [1.0f32; 16];
        let triangle = |z: f32| {
            [
                Projected { x: 0.0, y: 0.0, z, inv_w: 1.0, uv: Vec2::ZERO, model: V3(0.0, 0.0, 0.0), color: [1.0; 4] },
                Projected { x: 4.0, y: 0.0, z, inv_w: 1.0, uv: Vec2::ZERO, model: V3(0.0, 0.0, 0.0), color: [1.0; 4] },
                Projected { x: 0.0, y: 4.0, z, inv_w: 1.0, uv: Vec2::ZERO, model: V3(0.0, 0.0, 0.0), color: [1.0; 4] },
            ]
        };
        let draw = |pixels: &mut [[u8; 4]; 16], depth: &mut [f32; 16], z: f32, color: [f32; 4]| {
            raster_triangle(
                pixels, depth, 4, 4, triangle(z), Cull::None, true, false,
                |_, _, _| color,
            );
        };
        draw(&mut pixels, &mut depth, 0.8, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(pixels[0], [255, 0, 0, 255]);
        assert!((depth[0] - 0.8).abs() < 1e-6);
        draw(&mut pixels, &mut depth, 0.2, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(pixels[0], [0, 0, 255, 255]);
        assert!((depth[0] - 0.2).abs() < 1e-6);
        draw(&mut pixels, &mut depth, 0.9, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(pixels[0], [0, 0, 255, 255]);
        draw(&mut pixels, &mut depth, 0.2, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(pixels[0], [0, 255, 0, 255]);
        assert_eq!(pixels[15], [0, 0, 0, 0]);
    }

    #[test]
    fn camera_orbit_damps_to_radius_and_turns() {
        let art = dummy_art();
        let mut mountain = Mountain::new();
        mountain.main(false);
        assert!(mountain.orbit == Orbit::Main);
        let start_angle = mountain.angle;
        for _ in 0..600 {
            mountain.move_camera(&art);
        }
        let eye = mountain.camera.eye;
        assert!((eye.xz().length() - 15.0).abs() < 0.05, "{eye:?}");
        assert!((eye.1 - 3.0).abs() < 0.05, "{eye:?}");
        assert!(eye.angle() < start_angle - 0.5);
        let forward = mountain.camera.rotation.forward();
        let toward_centre = (CENTRE - eye).unit();
        assert!(forward.dot(toward_centre) > 0.98);
    }

    #[test]
    fn camera_travel_takes_the_shorter_inward_route() {
        let from = Camera::new(V3(0.0, 7.0, 10.0), V3(0.0, 7.0, 0.0));
        let to = Camera::new(V3(0.0, 7.0, 0.0), V3(10.0, 7.0, 0.0));
        let travel = Travel::new(from, to, None, true);
        let start = from.rotation.forward().angle();
        let short = calc::angle_diff(start, to.rotation.forward().angle());
        let long = short - TAU.copysign(short);
        let mid = from.eye.arc(to.eye, 0.5);
        let distance = |turn: f32| (mid + V3::polar(start + turn * 0.5, 1.0, 0.0)).length();
        let chosen = if distance(short) < distance(long) { short } else { long };
        assert!((travel.turn - chosen).abs() < 1e-6);
        let other = if chosen == short { long } else { short };
        assert!(distance(travel.turn) <= distance(other) + 1e-6);
        assert!(((travel.from.target - from.eye).length() - 0.5).abs() < 1e-6);
        assert!(travel.duration >= 0.3 && travel.duration <= 1.1);
        let fixed = Travel::new(from, to, Some(2.0), false);
        assert_eq!(fixed.duration, 2.0);
        assert_eq!(fixed.from.target, from.target);
        let same = Camera::new(V3(0.0, 7.0, 10.0), V3(0.0, 7.0, 0.0));
        let zero = Travel::new(same, same, None, false);
        assert_eq!(zero.turn, 0.0);
    }

    #[test]
    fn core_door_opens_only_away_from_main_orbit() {
        let art = dummy_art();
        let console = dummy_console();
        let mut mountain = Mountain::new();
        mountain.area = Some(9);
        mountain.orbit = Orbit::Still;
        for _ in 0..70 {
            mountain.tick(&art, &console, false, 0.0, 1.0);
        }
        assert!((mountain.door - 1.0).abs() < 1e-3, "{}", mountain.door);
        assert!(mountain.mist.abs() < 1e-3);
        mountain.orbit = Orbit::Main;
        for _ in 0..70 {
            mountain.tick(&art, &console, false, 0.0, 1.0);
        }
        assert!(mountain.door < 1e-3, "{}", mountain.door);
        assert!((mountain.mist - 1.0).abs() < 1e-3, "{}", mountain.mist);
        mountain.area = Some(8);
        mountain.orbit = Orbit::Still;
        for _ in 0..70 {
            mountain.tick(&art, &console, false, 0.0, 1.0);
        }
        assert!(mountain.door < 1e-3);
        assert_eq!(core_wall_offset(0.0), V3(0.0, 0.0, 0.0));
        assert_eq!(core_wall_offset(1.0), V3(1.5, -1.5, -1.0));
        let halfway = core_wall_offset(0.5);
        assert!((halfway.0 - 0.75).abs() < 1e-6);
        assert!((halfway.1 + 0.75).abs() < 1e-6);
        assert!((halfway.2 + 0.5).abs() < 1e-6);
    }

    #[test]
    fn light_state_cross_fade_blends_and_interrupts() {
        let rotation = Rotation::facing(V3(0.0, 0.0, -1.0));
        let mut light = Light::new(0, rotation);
        assert_eq!((light.current, light.next, light.target), (0, 0, 0));
        assert_eq!(light.mix, 1.0);
        let start = render::fog_color(&light);
        assert!((start[0] - 1.0 / 255.0).abs() < 1e-6);
        light.target = 1;
        light.advance();
        assert_eq!(light.next, 1);
        assert_eq!(light.mix, 0.0);
        light.advance();
        assert!((light.mix - DELTA).abs() < 1e-5);
        let mixed = render::fog_color(&light);
        assert!(mixed[0] > start[0]);
        for _ in 0..100 {
            light.advance();
        }
        assert_eq!(light.current, 1);
        assert_eq!(light.mix, 1.0);
        let end = render::fog_color(&light);
        assert!((end[0] - 19.0 / 255.0).abs() < 1e-6);

        // Changing the target mid-fade runs the old transition out at speed 4.
        light.target = 0;
        light.advance();
        assert_eq!(light.next, 0);
        assert_eq!(light.mix, 0.0);
        light.advance();
        let before = light.mix;
        light.target = 2;
        light.advance();
        assert!((light.mix - before - DELTA * 4.0).abs() < 1e-5);

        let mut stars = Light::new(0, rotation);
        stars.target = 3;
        stars.advance();
        assert_eq!(stars.next, 3);
        assert!((stars.stars - DELTA * 1.5).abs() < 1e-5);
        assert_eq!(stars.rotation(rotation).0, rotation.0);
        let mut leaving = Light::new(3, rotation);
        assert_eq!(leaving.stars, 1.0);
        leaving.target = 0;
        leaving.advance();
        assert_eq!(leaving.next, 0);
        assert!((leaving.stars - (1.0 - DELTA)).abs() < 1e-5);
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn supplied_mountain_meshes_and_views_match_originals() {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let content = Content::open(Path::new(&game)).unwrap();
        let overworld = open_atlas(&content, "Overworld", AtlasFormat::Loose).unwrap();
        let art = Art::load(&content, &overworld).unwrap();
        assert_eq!(art.terrain.faces.len(), 10_595);
        assert_eq!(art.wall.faces.len(), 19);
        assert_eq!(art.buildings.faces.len(), 33_418);
        assert_eq!(art.moon.faces.len(), 2_316);
        assert_eq!(art.bird.faces.len(), 1_566);
        assert_eq!(
            art.terrain.faces.len()
                + art.wall.faces.len()
                + art.buildings.faces.len()
                + art.moon.faces.len()
                + art.bird.faces.len(),
            47_914
        );
        assert_eq!(art.views.len(), 11);
        assert_eq!(
            art.views.iter().map(|view| view.state).collect::<Vec<_>>(),
            vec![0, 0, 0, 1, 2, 2, 0, 1, 0, 2, 3]
        );
        assert!(art.states.iter().all(|state| {
            state.terrain.width == 2048
                && state.buildings.width == 2048
                && state.sky.width == 4096
        }));
        assert_eq!((art.lunar.width, art.lunar.height), (1024, 1024));
        assert_eq!((art.fog.width, art.fog.height), (2048, 512));
        assert_eq!(art.runs[0].len(), 10);
        assert_eq!(art.runs[1].len(), 10);
    }
}
