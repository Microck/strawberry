//! `OverworldReflectionsFall`: Reflection's fall from the mountain, in 3D.
//!
//! The original plays this as a scene of its own between the plateau and room
//! `04` of Reflection. A windowed `Application` runs it while the level waits;
//! direct `Level` play and headless traces keep loading the room at once.

use std::rc::Rc;

use crate::atlas::Image;
use crate::menu::{Canvas, MenuArt, Snowfall, Wiggler, blank, cube_out, flag};
use crate::player::Vec2;
use crate::runtime::{Content, DELTA, Frame, Random, calc};

use super::render::{self, Drift, ExtraBillboard, Flake, Frustum};
use super::{CALM, Camera, Light, Mountain, Orbit, Travel, V3};

/// `OverworldReflectionsFall.startCamera`.
pub(crate) fn start_camera() -> Camera {
    Camera::new(V3(-8.0, 12.0, -0.4), V3(-2.0, 9.0, -0.5))
}

/// `OverworldReflectionsFall.fallCamera`.
pub(crate) fn fall_camera() -> Camera {
    Camera::new(V3(-10.0, 6.0, -0.4), V3(-4.25, 1.5, -1.25))
}

/// The camera after `SnapCamera(-1, startCamera + forward * 2)`.
pub(crate) fn snap_camera() -> Camera {
    let start = start_camera();
    let eye = start.eye + (start.target - start.eye).unit() * 2.0;
    Camera::new(eye, start.target)
}

/// Maddy3D's falling billboard, including its `marker/Fall` animation.
struct Maddy {
    position: V3,
    frame: f32,
    frame_speed: f32,
    alpha: f32,
    wiggle: Wiggler,
    frame_count: usize,
    /// Maddy3D sets `Image.Texture` in its first `Update`; the constructor's
    /// billboard has no texture and is not drawn.
    textured: bool,
    fall: Option<MaddyFall>,
}

impl Maddy {
    /// `Maddy3D.Falling`: two frames at 2 fps, at full size and alpha.
    fn falling(frame_count: usize) -> Self {
        Self {
            position: V3(0.0, 0.0, 0.0),
            frame: 0.0,
            frame_speed: 2.0,
            alpha: 1.0,
            wiggle: Wiggler::new(0.5, 3.0),
            frame_count,
            textured: false,
            fall: None,
        }
    }

    /// `Maddy3D.Update`: base components (wiggler, then the fall coroutine),
    /// then the sprite frame and the approach towards full alpha.
    fn update(&mut self) {
        self.wiggle.update();
        let mut finished = false;
        if let Some(fall) = &mut self.fall {
            finished = !fall.tick(&mut self.position);
        }
        if finished {
            self.fall = None;
        }
        if self.frame_count > 0 {
            self.frame += DELTA * self.frame_speed;
            if self.frame >= self.frame_count as f32 {
                self.frame -= self.frame_count as f32;
            }
            self.textured = true;
        }
        self.alpha = calc::approach(self.alpha, flag(true), DELTA * 4.0);
    }

    fn frame_index(&self) -> usize {
        (self.frame as usize).min(self.frame_count.saturating_sub(1))
    }

    /// `1 + Wiggler.Value * 0.2`, before the distance scale of `BeforeRender`.
    fn scale_factor(&self) -> f32 {
        1.0 + self.wiggle.value() * 0.2
    }
}

/// `MaddyFall`: the coroutine that carries Maddy from the start target to the
/// fall target, with one `yield return null` per tick.
struct MaddyFall {
    p: f32,
    step: f32,
    start: V3,
    end: V3,
}

impl MaddyFall {
    fn new(start: V3, end: V3, duration: f32) -> Self {
        Self {
            p: 0.0,
            step: DELTA / duration,
            start,
            end,
        }
    }

    /// One tick of the coroutine. False on the tick it finishes.
    fn tick(&mut self, position: &mut V3) -> bool {
        if self.p < 1.0 {
            *position = self.start + (self.end - self.start) * self.p;
            self.p += self.step;
            true
        } else {
            false
        }
    }
}

/// `FadeWipe(this, wipeIn: false, delegate)` with its default duration.
struct FallWipe {
    percent: f32,
    completed: bool,
    ending: bool,
}

impl FallWipe {
    fn new() -> Self {
        Self {
            percent: 0.0,
            completed: false,
            ending: false,
        }
    }

    /// One `ScreenWipe.Update`. True on the update that runs `OnComplete`.
    fn update(&mut self) -> bool {
        if !self.completed {
            if self.percent < 1.0 {
                self.percent = calc::approach(self.percent, 1.0, DELTA / 0.5);
            } else {
                self.completed = true;
            }
        } else if !self.ending {
            self.ending = true;
            return true;
        }
        false
    }

    /// `FadeWipe.Render` with `wipeIn = false`: black at `Ease.CubeOut`.
    fn opacity(&self) -> f32 {
        cube_out(self.percent)
    }
}

#[derive(Default, Clone, Copy, Debug)]
struct RoutineEvents {
    start_ease: bool,
    jitter: Option<V3>,
    start_maddy_fall: bool,
    fall_ease: bool,
    zoom_ease: bool,
    start_wipe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoutineStage {
    Start,
    Jitter,
    AfterJitter,
    AfterAdd,
    FallWait,
    ZoomWait,
    Done,
}

/// `OverworldReflectionsFall.Routine`, with Monocle's coroutine waits: a
/// yielded float sets the timer and is subtracted on the following updates.
struct FallRoutine {
    wait: f32,
    stage: RoutineStage,
    jitter_index: u8,
}

impl FallRoutine {
    fn new() -> Self {
        Self {
            wait: 0.0,
            stage: RoutineStage::Start,
            jitter_index: 0,
        }
    }

    fn update(&mut self, random: &mut Random, start_target: V3) -> RoutineEvents {
        let mut events = RoutineEvents::default();
        if self.wait > 0.0 {
            self.wait -= DELTA;
            return events;
        }
        match self.stage {
            RoutineStage::Start => {
                events.start_ease = true;
                self.jitter_index = 0;
                events.jitter = Some(jitter(random, start_target));
                self.stage = RoutineStage::Jitter;
                self.wait = 0.01;
            }
            RoutineStage::Jitter => {
                self.jitter_index += 1;
                if self.jitter_index < 30 {
                    events.jitter = Some(jitter(random, start_target));
                    self.wait = 0.01;
                } else {
                    self.stage = RoutineStage::AfterJitter;
                    self.wait = 0.1;
                }
            }
            RoutineStage::AfterJitter => {
                events.start_maddy_fall = true;
                self.stage = RoutineStage::AfterAdd;
                self.wait = 0.1;
            }
            RoutineStage::AfterAdd => {
                events.fall_ease = true;
                self.stage = RoutineStage::FallWait;
                self.wait = 4.0;
            }
            RoutineStage::FallWait => {
                self.stage = RoutineStage::ZoomWait;
                self.wait = 0.25;
            }
            RoutineStage::ZoomWait => {
                events.zoom_ease = true;
                events.start_wipe = true;
                self.stage = RoutineStage::Done;
            }
            RoutineStage::Done => {}
        }
        events
    }
}

fn jitter(random: &mut Random, target: V3) -> V3 {
    target
        + V3(
            random.range_f32(-0.05, 0.05),
            random.range_f32(-0.05, 0.05),
            random.range_f32(-0.05, 0.05),
        )
}

/// The 3D mountain fall between Reflection's plateau and its fall room.
pub struct FallScene {
    art: Rc<MenuArt>,
    mountain: Mountain,
    frames: Vec<Image>,
    maddy: Maddy,
    routine: FallRoutine,
    wipe: Option<FallWipe>,
    force_near_fog: bool,
    scene_time: f32,
    done: bool,
}

impl FallScene {
    /// Builds the scene with its supplied mountain and `marker/Fall` art.
    pub fn new(art: Rc<MenuArt>, content: &Content) -> Result<Self, String> {
        let frames = super::assets::fall_frames(content)?;
        let snap = snap_camera();
        // HiresSnow is built before Snow3D, and Snow3D starts at range 30
        // until its first Update sets 20.
        let mut random = Random::new(0);
        let foreground = Snowfall::new(CALM, &mut random);
        let initial = Frustum::new(snap, 30.0);
        let flakes: Vec<Flake> = (0..400)
            .map(|_| Flake::new(&mut random, initial).with_alpha(1.0))
            .collect();
        let mut mountain = Mountain::new();
        mountain.camera = snap;
        mountain.untilted = snap;
        mountain.light = Light::new(0, snap.rotation);
        mountain.particle_alpha = 0.0;
        mountain.foreground = foreground;
        mountain.flakes = flakes;
        mountain.last_view = Frustum::new(snap, 0.0);
        mountain.random = random;
        let maddy = Maddy::falling(frames.len());
        Ok(Self {
            art,
            mountain,
            frames,
            maddy,
            routine: FallRoutine::new(),
            wipe: None,
            force_near_fog: false,
            scene_time: 0.0,
            done: false,
        })
    }

    fn ease_to(&mut self, to: Camera, duration: f32) {
        // MountainRenderer.EaseCamera(-1, camera, duration)
        self.mountain.offset = Vec2::ZERO;
        self.mountain.orbit = Orbit::Still;
        self.mountain.travel = Some(Travel::new(self.mountain.camera, to, Some(duration), true));
    }

    /// Advances one update of `OverworldReflectionsFall`. True when the wipe
    /// callback hands back to the level.
    pub fn tick(&mut self) -> bool {
        if self.done {
            return true;
        }
        let wipe_before = self.wipe.is_some();
        self.scene_time += DELTA;
        // Snow3D.Update, before the renderer, with the previous camera.
        let view = Frustum::new(self.mountain.camera, 20.0);
        if calc::scene_interval(self.scene_time, DELTA, 0.05) {
            self.mountain.last_view = view;
        }
        let drift = Drift::new(&self.mountain.light);
        for flake in &mut self.mountain.flakes {
            flake.tick(
                view,
                self.mountain.last_view,
                &drift,
                &mut self.mountain.random,
            );
        }
        // Maddy3D.Update, then the routine entity.
        self.maddy.update();
        let start = start_camera();
        let events = self.routine.update(&mut self.mountain.random, start.target);
        if events.start_ease {
            self.ease_to(start, 0.4);
            self.maddy.position = start.target;
        }
        if let Some(position) = events.jitter {
            self.maddy.position = position;
        }
        if events.start_maddy_fall {
            self.maddy.fall = Some(MaddyFall::new(
                start.target,
                fall_camera().target,
                4.0 + 0.1,
            ));
        }
        if events.fall_ease {
            self.ease_to(fall_camera(), 4.0);
            self.force_near_fog = true;
        }
        if events.zoom_ease {
            let fall = fall_camera();
            let forward = self.mountain.camera.rotation.forward();
            self.ease_to(Camera::new(fall.eye + forward * 3.0, fall.target), 0.5);
        }
        if events.start_wipe {
            self.wipe = Some(FallWipe::new());
        }
        // MountainRenderer.Update, after the entities.
        self.mountain.time += DELTA;
        self.mountain.light.advance();
        self.mountain.move_camera(&self.art.mountain);
        self.mountain.mist = calc::approach(
            self.mountain.mist,
            flag(self.force_near_fog),
            DELTA * 4.0,
        );
        // HiresSnow.Update, after the mountain renderer.
        self.mountain.foreground.update(CALM, &mut self.mountain.random);
        // A renderer added during this update starts on the next one.
        if wipe_before {
            let finished = match &mut self.wipe {
                Some(wipe) => wipe.update(),
                None => false,
            };
            if finished {
                self.done = true;
                return true;
            }
        }
        false
    }

    /// Draws the 3D mountain, its snow and Maddy3D, then the fade wipe.
    pub fn draw(&self, frame: &mut Frame) {
        frame.clear([0, 0, 0, 255]);
        let mut canvas = Canvas {
            art: &self.art,
            image: blank(),
            time: self.mountain.time,
        };
        let first = &self.frames[0];
        let aspect = first.height as f32 / first.width.max(1) as f32;
        let extra = self.maddy.textured.then(|| ExtraBillboard {
            frame: &self.frames[self.maddy.frame_index()],
            position: self.maddy.position,
            alpha: self.maddy.alpha,
            scale_factor: self.maddy.scale_factor(),
            hide_down: -1.0,
            aspect,
        });
        render::draw(
            &self.mountain,
            &self.art.mountain,
            &mut canvas.image,
            extra,
        );
        canvas.vignette();
        self.mountain.draw_snow(&mut canvas);
        if let Some(wipe) = &self.wipe {
            canvas.blackout(wipe.opacity());
        }
        canvas.put(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflection_fall_camera_eases_from_start_to_fall_and_zooms() {
        let start = start_camera();
        assert_eq!(start.eye, V3(-8.0, 12.0, -0.4));
        assert_eq!(start.target, V3(-2.0, 9.0, -0.5));
        let fall = fall_camera();
        assert_eq!(fall.eye, V3(-10.0, 6.0, -0.4));
        assert_eq!(fall.target, V3(-4.25, 1.5, -1.25));
        let snap = snap_camera();
        assert_eq!(snap.target, start.target);
        assert!(((snap.eye - start.eye).length() - 2.0).abs() < 1e-5);

        // SnapCamera(-1, snap), then EaseCamera(-1, startCamera, 0.4).
        let mut travel = Travel::new(snap, start, Some(0.4), true);
        assert_eq!(travel.duration, 0.4);
        let near = snap.eye + (start.target - snap.eye).unit() * 0.5;
        assert!((travel.from.target - near).length() < 1e-5);
        let mut camera = snap;
        for tick in 1..=24 {
            camera = travel.advance();
            if tick < 24 {
                assert!(travel.progress < 1.0);
            }
        }
        assert_eq!(travel.progress, 1.0);
        assert_eq!(camera.eye, start.eye);
        assert_eq!(camera.target, start.target);
        assert!((camera.rotation.forward() - start.rotation.forward()).length() < 1e-5);

        // EaseCamera(-1, fallCamera, 4.0) completes on its 241st update.
        let mut travel = Travel::new(start, fall, Some(4.0), true);
        for _ in 0..240 {
            travel.advance();
        }
        assert!(travel.progress < 1.0);
        let camera = travel.advance();
        assert_eq!(travel.progress, 1.0);
        assert_eq!(camera.eye, fall.eye);
        assert_eq!(camera.target, fall.target);
        assert!((camera.rotation.forward() - fall.rotation.forward()).length() < 1e-5);

        // The final zoom looks three units along fallCamera's forward.
        let zoom = Camera::new(fall.eye + fall.rotation.forward() * 3.0, fall.target);
        let mut travel = Travel::new(fall, zoom, Some(0.5), true);
        let mut camera = fall;
        for _ in 0..30 {
            camera = travel.advance();
        }
        assert_eq!(travel.progress, 1.0);
        assert_eq!(camera.eye, zoom.eye);
        assert_eq!(camera.target, zoom.target);
        assert!(((camera.eye - fall.eye).length() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn reflection_fall_maddy_follows_its_curve_and_animation() {
        let start = start_camera();
        let fall = fall_camera();
        let mut maddy = Maddy::falling(2);
        assert_eq!(maddy.frame_index(), 0);
        assert_eq!(maddy.position, V3(0.0, 0.0, 0.0));
        assert_eq!(maddy.alpha, 1.0);
        for tick in 1..=120 {
            maddy.update();
            let expected = usize::from(tick % 60 >= 30);
            assert_eq!(maddy.frame_index(), expected, "tick {tick}");
            assert_eq!(maddy.alpha, 1.0);
        }

        // The coroutine sets one position per tick for 247 ticks, then ends
        // on the next update without moving Maddy again.
        let duration = 4.0 + 0.1;
        let step = DELTA / duration;
        let mut maddy = Maddy::falling(2);
        maddy.fall = Some(MaddyFall::new(start.target, fall.target, duration));
        let mut positions = 0;
        for tick in 1..=248 {
            maddy.update();
            if tick <= 247 {
                positions += 1;
                let p = (tick - 1) as f32 * step;
                let expected = start.target + (fall.target - start.target) * p;
                assert!(
                    (maddy.position - expected).length() < 2e-4,
                    "tick {tick}: {:?} vs {:?}",
                    maddy.position,
                    expected
                );
            }
        }
        assert_eq!(positions, 247);
        assert!(maddy.fall.is_none());
        assert!((maddy.position - fall.target).length() < 1e-3);

        let mut maddy = Maddy::falling(2);
        maddy.fall = Some(MaddyFall::new(start.target, fall.target, duration));
        for _ in 0..124 {
            maddy.update();
        }
        let half = start.target + (fall.target - start.target) * 0.5;
        assert!((maddy.position - half).length() < 1e-3, "{:?}", maddy.position);
    }

    #[test]
    fn reflection_fall_routine_and_wipe_match_the_original_timing() {
        let start = start_camera();
        let fall = fall_camera();
        let mut routine = FallRoutine::new();
        let mut random = Random::new(0);
        let mut maddy = Maddy::falling(2);
        let mut wipe: Option<FallWipe> = None;
        let mut events_log = Vec::new();
        let mut done_tick = None;
        for tick in 1..=400 {
            let wipe_before = wipe.is_some();
            maddy.update();
            let events = routine.update(&mut random, start.target);
            if events.start_ease {
                maddy.position = start.target;
                events_log.push((tick, "start"));
            }
            if let Some(position) = events.jitter {
                maddy.position = position;
                events_log.push((tick, "jitter"));
            }
            if events.start_maddy_fall {
                maddy.fall = Some(MaddyFall::new(start.target, fall.target, 4.0 + 0.1));
                events_log.push((tick, "maddy"));
            }
            if events.fall_ease {
                events_log.push((tick, "fall"));
            }
            if events.zoom_ease {
                events_log.push((tick, "zoom"));
            }
            if events.start_wipe {
                wipe = Some(FallWipe::new());
                events_log.push((tick, "wipe"));
            }
            if wipe_before && let Some(wipe) = &mut wipe && wipe.update() {
                done_tick = Some(tick);
                break;
            }
        }
        let at = |name: &str| {
            events_log
                .iter()
                .filter(|(_, event)| *event == name)
                .map(|(tick, _)| *tick)
                .collect::<Vec<_>>()
        };
        assert_eq!(at("start"), vec![1]);
        let jitter = at("jitter");
        assert_eq!(jitter.len(), 30);
        assert_eq!((jitter[0], *jitter.last().unwrap()), (1, 59));
        assert_eq!(at("maddy"), vec![68]);
        assert_eq!(at("fall"), vec![75]);
        assert_eq!(at("zoom"), vec![333]);
        assert_eq!(at("wipe"), vec![333]);
        assert_eq!(done_tick, Some(365));
        assert!(maddy.fall.is_none());

        let mut wipe = FallWipe::new();
        assert_eq!(wipe.opacity(), 0.0);
        for _ in 0..30 {
            assert!(!wipe.update());
        }
        assert_eq!(wipe.percent, 1.0);
        assert_eq!(wipe.opacity(), 1.0);
        assert!(!wipe.update());
        assert!(wipe.update());
        assert!(!wipe.update());
    }
}
