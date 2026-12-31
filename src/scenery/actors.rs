//! Shared room actors. The chapter stages still own their scripted instances.
use super::*;

#[derive(Clone)]
pub(crate) struct Actors {
    pub(crate) doors: resort::Doors,
    pub(crate) camp: forsaken_city::Campsite,
    pub(crate) phone: Option<old_site::IdlePhone>,
    pub(crate) gondola: Option<ridge::Gondola>,
    pub(crate) bird: Option<birds::Bird>,
    pub(crate) props: props::Props,
    pub(crate) leaving: Option<props::Props>,
    pub(crate) random: Random,
    city_actions: Vec<forsaken_city::Action>,
    phone_actions: Vec<old_site::Action>,
    ticks: usize,
    brightness: f32,
}

impl Actors {
    pub(crate) fn transition(&mut self, player: &Player) {
        self.props.transition(player, &mut self.random);
        if let Some(old) = &mut self.leaving {
            old.transition(player, &mut self.random)
        }
    }
    pub(crate) fn load(
        room: &Room,
        session: &Session,
        world: &solids::World,
        water: &Boundaries,
        at: Vec2,
        mut random: Random,
    ) -> Self {
        let area = session.area.id;
        let mut city_actions = Vec::new();
        let mut phone_actions = Vec::new();
        let camp = if area == 2 {
            forsaken_city::Campsite::load(room, session, &mut city_actions)
        } else {
            forsaken_city::Campsite::default()
        };
        let doors = if area != 3 {
            resort::Doors::load(room)
        } else {
            resort::Doors::default()
        };
        let phone = room
            .entities
            .iter()
            .find(|e| area != 2 && e.name == "payphone")
            .map(|e| {
                let position = Point {
                    x: room.bounds.x as f32 + e.position.x,
                    y: room.bounds.y as f32 + e.position.y,
                };
                old_site::IdlePhone::new(position, &mut phone_actions)
            });
        // A parked car is scenery here. Only the Ridge stage registers the ride's solids.
        let gondola = room
            .entities
            .iter()
            .find(|e| e.name == "gondola" && e.attributes.bool("active") == Some(false))
            .and_then(|e| ridge::Gondola::from_entity(e, room));
        let bird = birds::Bird::load(room, session, at);
        let props = props::Props::load(room, session, world, water, &mut random);
        Self {
            camp,
            doors,
            phone,
            gondola,
            bird,
            props,
            random,
            city_actions,
            phone_actions,
            ticks: 0,
            brightness: 0.,
            leaving: None,
        }
    }
}

fn masks(doors: &[resort::Door], flaps: &[resort::Trapdoor], out: &mut Vec<lighting::Occluder>) {
    for door in doors.iter().filter(|door| door.is_shut()) {
        out.push(lighting::Occluder {
            x: door.position.x as i32 - 1,
            y: door.position.y as i32 - 24,
            width: 2,
            height: 24,
            alpha: 1.,
        });
    }
    for flap in flaps.iter().filter(|f| f.is_shut) {
        out.push(lighting::Occluder {
            x: flap.position.x as i32,
            y: flap.position.y as i32 + 6,
            width: 24,
            height: 2,
            alpha: 1.,
        });
    }
}

impl Level {
    pub(crate) fn begin_actors(&mut self) {
        for action in std::mem::take(&mut self.place.actors.city_actions) {
            self.follow_city(action)
        }
        for action in std::mem::take(&mut self.place.actors.phone_actions) {
            self.follow_site(action)
        }
        for (i, (event, at)) in self
            .place
            .actors
            .props
            .sounds(self.camera)
            .into_iter()
            .enumerate()
        {
            self.start_lasting(Lasting::Scenery(i), event, at);
        }
    }
    pub(crate) fn update_actors(&mut self) {
        let actors = &mut self.place.actors;
        actors.ticks += 1;
        if !actors.camp.bonfires.is_empty() && actors.ticks % 15 == 0 {
            actors.brightness = actors.random.range_f32(0.5, 1.);
        }
        if let Some(memorial) = &mut actors.camp.memorial {
            memorial.update(
                to_solids(self.player.hitbox()),
                self.player.state() == State::Dead,
                self.save.session().dreaming,
                &self.interface.inscription,
                &mut actors.city_actions,
            );
        }
        let city = std::mem::take(&mut actors.city_actions);
        let doors = actors.doors.update(&self.player, &self.place.solids);
        let phone = actors
            .phone
            .as_mut()
            .map(|p| p.update(self.now, self.camera))
            .unwrap_or_default();
        actors
            .props
            .update(&self.player, self.save.session(), &mut actors.random);
        let mut cues = Vec::new();
        if let Some(bird) = &mut actors.bird {
            if self.credits.is_some() {
                bird.credits_wait(self.player.dummy_animation)
            }
            cues.extend(bird.update(
                &self.player,
                self.save.session_mut(),
                &mut self.climb.sky.random,
                self.camera.x,
            ));
            self.climb
                .sky
                .consume(bird.startle_draws(self.now, self.tick));
        }
        for action in city {
            self.follow_city(action)
        }
        for action in doors {
            self.follow_resort(action)
        }
        for action in phone {
            self.follow_site(action)
        }
        for (event, at) in cues {
            self.play_sound(event, at, &[])
        }
        self.move_scenery_sounds();
    }
    pub(crate) fn move_scenery_sounds(&mut self) {
        if self.sound.is_some() {
            for (i, (_, at)) in self
                .place
                .actors
                .props
                .sounds(self.camera)
                .into_iter()
                .enumerate()
            {
                self.move_lasting(Lasting::Scenery(i), at)
            }
        }
    }
    pub(crate) fn actor_masks(&self, out: &mut Vec<lighting::Occluder>) {
        let doors = &self.place.actors.doors;
        masks(&doors.doors, &doors.trapdoors, out);
        if let Some(Story::Resort(story)) = &self.place.story {
            story.draw_with(|cast| masks(cast.doors, cast.trapdoors, out));
        }
    }
    pub(crate) fn actor_lights(&self, out: &mut Vec<lighting::Light>) {
        let actors = &self.place.actors;
        out.extend(actors.props.lights().map(|(light, _)| light));
        out.extend(actors.bird.as_ref().and_then(birds::Bird::light));
        for fire in actors
            .camp
            .bonfires
            .iter()
            .filter(|f| f.mode == forsaken_city::BonfireMode::Lit)
        {
            out.push(lighting::Light {
                x: fire.position.x,
                y: fire.position.y - 6.,
                color: [219, 112, 147, 255],
                alpha: actors.fire_alpha(),
                start: 32.,
                end: 64.,
                visible: true,
            });
        }
        if let Some(p) = &actors.phone
            && p.phone.lit
        {
            out.push(lighting::Light {
                x: p.phone.position.x - 6.,
                y: p.phone.position.y - 45.,
                color: lighting::WHITE,
                alpha: 1.,
                start: 8.,
                end: 96.,
                visible: true,
            });
        }
    }
    pub(crate) fn actor_bloom(&self, scene: &mut color_grade::BloomScene) {
        let actors = &self.place.actors;
        for (l, radius) in actors.props.lights() {
            scene.add_point(l.x, l.y, l.alpha, radius)
        }
        for fire in actors
            .camp
            .bonfires
            .iter()
            .filter(|f| f.mode == forsaken_city::BonfireMode::Lit)
        {
            scene.add_point(
                fire.position.x,
                fire.position.y - 6.,
                actors.fire_alpha(),
                32.,
            );
        }
        if let Some(p) = &actors.phone
            && p.phone.lit
        {
            scene.add_point(p.phone.position.x - 6., p.phone.position.y - 45., 0.8, 8.);
        }
    }
    pub(crate) fn draw_props(&self, frame: &mut Frame, layer: props::Layer) {
        let actors = &self.place.actors;
        let fade = if let Some(Transition::Moving(pan)) = &self.transition {
            pan.progress
        } else {
            1.
        };
        if let Some(old) = &actors.leaving {
            old.draw(self, frame, layer, 1. - fade)
        }
        actors.props.draw(self, frame, layer, fade);
    }
    pub(crate) fn draw_actors_back(&self, frame: &mut Frame) {
        let actors = &self.place.actors;
        self.draw_doors(frame, &actors.doors.doors, &actors.doors.trapdoors);
        if let Some(g) = &actors.gondola {
            self.draw_gondola_back(frame, g)
        }
        if let Some(phone) = &actors.phone {
            self.draw_phone(frame, &phone.phone)
        }
        if let Some(memorial) = &actors.camp.memorial {
            self.draw_monument(frame, memorial)
        }
        for fire in &actors.camp.bonfires {
            let image = fire_image(fire.animation, actors.ticks);
            self.draw_framed(frame, (&image.0, image.1), fire.position, (0.5, 1.), false);
        }
        if let Some(bird) = &actors.bird {
            bird.draw(self, frame, false)
        }
        if let Some(Story::Summit(story)) = &self.place.story {
            story.draw_with(|cast| {
                if let Some(granny) = cast.granny {
                    self.draw_framed(frame, granny.image(), granny.position, (0.5, 1.), true)
                }
            });
        }
    }
    pub(crate) fn draw_actors_front(&self, frame: &mut Frame) {
        let actors = &self.place.actors;
        if let Some(g) = &actors.gondola {
            self.draw_gondola_front(frame, g)
        }
        if let Some(bird) = &actors.bird {
            bird.draw(self, frame, true)
        }
        if let Some(Story::Summit(story)) = &self.place.story {
            story.draw_with(|cast| {
                for (at, image) in cast.granny.into_iter().flat_map(ridge::Granny::letters) {
                    self.draw_framed(
                        frame,
                        ("characters/oldlady/ha", image),
                        at,
                        (0.5, 0.5),
                        false,
                    );
                }
            });
        }
    }
    pub(crate) fn draw_actor_hud(&self, frame: &mut Frame) {
        if self.freeze > 0. || self.pause.is_some() || self.is_retrying {
            return;
        }
        let actors = &self.place.actors;
        if let Some(bird) = &actors.bird {
            bird.draw_prompt(self, frame)
        }
        if let Some(m) = &actors.camp.memorial
            && m.alpha > 0.
            && !self.timer.completed
        {
            let view = self.view();
            let x = m.position.x - view.0 as f32;
            let x = if self.save.assists.mirror_mode {
                WIDTH as f32 - x
            } else {
                x
            };
            let at = (
                x * HUD_SCALE as f32,
                (m.position.y - view.1 as f32) * HUD_SCALE as f32,
            );
            self.interface.draw_memorial(
                frame.hud(),
                &self.interface.inscription.memorial,
                m,
                at,
                self.save.session().dreaming,
            );
        }
    }
}

impl Actors {
    fn fire_alpha(&self) -> f32 {
        let time = self.ticks as f32 * DELTA;
        let phase = time % 0.25;
        let base = self.brightness;
        (base + (phase * 4. * TAU).sin() * (1. - phase / 0.2).max(0.) * 0.25).clamp(0., 1.)
            * (time * 2.).min(1.)
    }
}

// Shared sprite drawing

impl Level {
    pub(crate) fn draw_monument(&self, frame: &mut Frame, memorial: &forsaken_city::Memorial) {
        let foot = (0.5, 1.);
        let at = (memorial.position.x, memorial.position.y);
        self.draw_named(frame, "scenery/memorial/memorial", at, foot, 0);
        if self.save.session().dreaming {
            let name = "scenery/memorial/floatytext";
            let image = self.clock / 6 % self.atlas.frames(name).count().max(1);
            // It is drawn from its top, 33 pixels over the foot.
            let at = Point {
                x: memorial.position.x,
                y: memorial.position.y - 33.0,
            };
            self.draw_framed(frame, (name, image), at, (0.5, 0.0), false);
        }
    }
    pub(crate) fn draw_phone(&self, frame: &mut Frame, phone: &old_site::Payphone) {
        let foot = (0.5, 1.);
        self.draw_framed(frame, phone.image(), phone.position, foot, false);
        if phone.blinks() {
            let at = (phone.position.x + phone.blink_x, phone.position.y);
            self.draw_named(frame, "cutscenes/payphone/blink", at, foot, 0);
        }
    }
    pub(crate) fn draw_gondola_back(&self, frame: &mut Frame, gondola: &ridge::Gondola) {
        self.draw_hanging(frame, "back", gondola.hook(), gondola.rotation);
        for (from, to) in gondola.ropes() {
            let steps = (to.x - from.x)
                .abs()
                .max((to.y - from.y).abs())
                .ceil()
                .max(1.0);
            let view = self.view();
            for step in 0..=steps as i32 {
                let part = step as f32 / steps;
                let x = (from.x + (to.x - from.x) * part) as i32 - view.0;
                let y = (from.y + (to.y - from.y) * part) as i32 - view.1;
                for y in [y, y + 1] {
                    if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
                        frame.pixels[y as usize * WIDTH + x as usize] = [0, 0, 0, 255];
                    }
                }
            }
        }
        let (left, right) = (gondola.left_cliff(), gondola.right_cliff());
        let name = |part| format!("objects/gondola/{part}");
        let plain = (1.0, 1.0);
        self.draw_scaled(
            frame,
            (&name("cliffsideLeft"), 0),
            left,
            (0.0, 1.0),
            plain,
            0.0,
            1.0,
        );
        let mirrored = (-1.0, 1.0);
        self.draw_scaled(
            frame,
            (&name("cliffsideRight"), 0),
            right,
            (0.0, 0.5),
            mirrored,
            0.0,
            1.0,
        );
    }
    pub(crate) fn draw_gondola_front(&self, frame: &mut Frame, gondola: &ridge::Gondola) {
        let hook = gondola.hook();
        self.draw_hanging(frame, "front", hook, gondola.rotation);
        self.draw_hanging(frame, "top", hook, gondola.top_rotation());
        if let Some(lever) = gondola.lever {
            let at = Point {
                x: hook.x + lever.offset.x,
                y: hook.y + lever.offset.y,
            };
            let name = format!("lever{:02}", lever.frame());
            self.draw_hanging(frame, &name, at, lever.rotation);
        }
    }
    pub(crate) fn draw_doors(
        &self,
        frame: &mut Frame,
        doors: &[resort::Door],
        trapdoors: &[resort::Trapdoor],
    ) {
        let foot = (0.5, 1.);
        for door in doors {
            self.draw_framed(frame, door.image(), door.position, foot, door.mirrored);
        }
        for trapdoor in trapdoors {
            let (name, image) = trapdoor.image();
            if let Some(sprite) = self.atlas.frame(name, image) {
                let (at, y) = match trapdoor.lifted {
                    // It turns about the middle of its image.
                    true => (sprite.height as f32, -1.0),
                    false => (0.0, 1.0),
                };
                let at = Point {
                    x: trapdoor.position.x,
                    y: trapdoor.position.y + 6.0 + at,
                };
                self.draw_sprite(frame, sprite, at, (0.0, 0.0), Point { x: 1.0, y }, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gameplay::tests::start;

    #[test]
    #[ignore = "needs a Celeste install"]
    fn summit_and_core_doors_stop_occluding_on_contact() {
        for (map, room) in [
            ("7-Summit", "d-03"),
            ("7H-Summit", "d-02"),
            ("9-Core", "02"),
            ("LostLevels", "g-06"),
        ] {
            let mut level = start(map, Some(room), None);
            let at = level.place.actors.doors.doors[0].position;
            let mask = |level: &Level| {
                level.light_occluders().iter().any(|m| {
                    m.x == at.x as i32 - 1
                        && m.y == at.y as i32 - 24
                        && m.width == 2
                        && m.height == 24
                })
            };
            assert!(mask(&level));
            level.player.set_position((at.x as i32, at.y as i32));
            level.update_actors();
            assert!(!mask(&level));
            if map == "7-Summit" {
                let at = level.place.actors.doors.trapdoors[0].position;
                level
                    .player
                    .set_position((at.x as i32 + 12, at.y as i32 + 12));
                level.player.speed.y = -60.;
                level.update_actors();
                let flap = &level.place.actors.doors.trapdoors[0];
                assert!(flap.lifted && !flap.is_shut);
                for _ in 0..60 {
                    level.update_actors()
                }
                assert!(!level.place.actors.doors.trapdoors[0].lifted);
            }
        }
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn old_site_memorial_reveals_text_and_only_lit_fires_shine() {
        for (map, room, burning) in [
            ("2-OldSite", "start", true),
            ("2H-OldSite", "start", true),
            ("2-OldSite", "end_0", false),
            ("2-OldSite", "end_2", true),
        ] {
            let mut level = start(map, Some(room), None);
            if room != "end_2" {
                let at = level.place.actors.camp.memorial.unwrap().position;
                level.player.set_place(vec2(at.x, at.y));
                for _ in 0..60 {
                    level.update_actors();
                }
                let m = level.place.actors.camp.memorial.unwrap();
                assert!(m.show && m.alpha == 1. && m.index > 0.);
            }
            let at = level.place.actors.camp.bonfires[0].position;
            assert_eq!(
                level
                    .light_sources()
                    .iter()
                    .any(|l| l.x == at.x && l.y == at.y - 6. && l.end == 64.),
                burning
            );
        }
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn shared_flocks_phone_and_parked_gondola_are_present() {
        for (map, room, n) in [
            ("0-Intro", "0b", 6),
            ("1-ForsakenCity", "s1", 7),
            ("3-CelestialResort", "roof07", 9),
            ("3-CelestialResort", "s0", 3),
            ("3-CelestialResort", "s3", 4),
            ("3H-CelestialResort", "back", 4),
            ("4-GoldenRidge", "b-00", 28),
            ("5H-MirrorTemple", "start", 6),
            ("6-Reflection", "04", 8),
        ] {
            let level = start(map, Some(room), None);
            assert_eq!(level.place.flock.birds().len(), n, "{map}/{room}");
        }
        let level = start("5-MirrorTemple", Some("a-00x"), None);
        let gondola = level.place.actors.gondola.as_ref().unwrap();
        assert!(gondola.lever.is_none());
        assert_eq!(gondola.position.x, level.place.bounds.x as f32 + 536.);
        let level = start("7-Summit", Some("credits-payphone"), None);
        assert!(level.place.actors.phone.is_some());
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn summit_c_side_granny_finishes_two_talks_then_disables_prompt() {
        let mut level = start("7X-Summit", Some("03"), None);
        let bounds = level.place.bounds;
        level.player.set_position((bounds.x + 3252, bounds.y + 136));
        level.player.facing = Facing::Right;
        let mut talks = 0;
        let mut boxes = 0;
        let mut speaking = false;
        for tick in 0..3000 {
            let mut input = Input::default();
            if level.by_talker() && level.cutscene().is_none() && tick % 30 == 0 {
                input.pressed.insert(Button::Talk);
                input.held.insert(Button::Talk);
            } else if level.cutscene().is_some() && tick % 10 == 0 {
                input.pressed.insert(Button::Confirm);
                input.held.insert(Button::Confirm);
            }
            let before = level.cutscene();
            level.tick(&input);
            if before.is_none() && level.cutscene() == Some("Granny") {
                talks += 1;
            }
            let Some(Story::Summit(story)) = &level.place.story else {
                panic!("left the summit")
            };
            story.draw_with(|cast| {
                let open = cast.textbox.is_some();
                if open && !speaking {
                    boxes += 1
                }
                speaking = open;
            });
        }
        assert_eq!((talks, boxes), (2, 2));
        assert_eq!(level.player.position(), (bounds.x + 3248, bounds.y + 136));
        assert!(level.has_control() && !level.by_talker());
    }
}
