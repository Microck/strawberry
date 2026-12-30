use super::*;
use std::f32::consts::FRAC_1_SQRT_2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dust_outlines_the_union_without_joining_opposite_screen_edges() {
        let mut dust = Frame::default();
        dust.clear([0; 4]);
        for x in 0..=4 {
            for y in 1..=3 {
                dust.blend(x, y, [20, 10, 30, 255]);
            }
        }
        let mut scene = Frame::default();
        composite_dust(&mut scene, &dust, 0.0);
        assert_eq!(scene.pixels[2 * WIDTH + 2], [20, 10, 30, 255]);
        assert!(scene.pixels[2 * WIDTH + 5][0] > 200);
        assert_eq!(scene.pixels[2 * WIDTH - 1], [0, 0, 0, 255]);
    }

    #[test]
    fn dream_stars_repeat_per_block_and_cycle_through_the_atlas() {
        let layout = |seed| dream_stars(seed, 32, 96).collect::<Vec<_>>();
        let stars = layout(71);
        assert_eq!(stars.len(), 33);
        assert_eq!(stars, layout(71));
        assert_ne!(stars, layout(72));
        let star = stars.iter().find(|star| star.layer == 0).unwrap();
        let mut frames = [0, 1, 2, 3].map(|i| star.image(i as f32));
        frames.sort();
        assert_eq!(frames, [0, 1, 1, 2]);
    }
}

#[derive(Debug, PartialEq)]
struct DreamStar {
    at: Vec2,
    layer: usize,
    phase: f32,
    color: usize,
}

fn dream_stars(seed: i32, width: i32, height: i32) -> impl Iterator<Item = DreamStar> {
    let mut random = Random::new(seed);
    let count = (width as f32 * height as f32 / 64.0 * 0.7) as usize;
    (0..count).map(move |_| DreamStar {
        at: vec2(
            random.next_f32() * width as f32,
            random.next_f32() * height as f32,
        ),
        layer: [0, 1, 1, 2, 2, 2][random.below(6)],
        phase: random.next_f32(),
        color: random.below(3),
    })
}

impl DreamStar {
    fn image(&self, time: f32) -> usize {
        match self.layer {
            0 => [1, 0, 1, 2][(self.phase * 4.0 + time) as usize % 4],
            1 => [1, 0][(self.phase * 2.0 + time) as usize % 2],
            _ => 0,
        }
    }

    fn tint(&self, awake: bool) -> [f32; 4] {
        if !awake {
            let alpha = 0.5 + self.layer as f32 * 0.25;
            let gray = 211.0 / 255.0 * alpha;
            return [gray, gray, gray, alpha];
        }
        let colors: [[u32; 3]; 3] = [
            [0xffef11, 0xff00d0, 0x08a310],
            [0x5fcde4, 0x7fb25e, 0xe0564c],
            [0x5b6ee1, 0xcc3b3b, 0x7daa64],
        ];
        let [_, r, g, b] = colors[self.layer][self.color].to_be_bytes();
        [r, g, b, 255].map(|c| f32::from(c) / 255.0)
    }
}

impl Level {
    pub(super) fn draw_dream_block(
        &self,
        frame: &mut Frame,
        block: &traversal::DreamBlock,
        rect: solids::Rect,
    ) {
        let (left, top) = self.view();
        if rect.right() < left
            || rect.bottom() < top
            || rect.x > left + WIDTH as i32
            || rect.y > top + HEIGHT as i32
        {
            return;
        }
        let mut area = rect;
        if block.shaking {
            let mut random = Random::new(self.clock as i32);
            area.x += random.below(3) as i32 - 1;
            area.y += random.below(3) as i32 - 1;
        }
        let (back, edge) = if block.awake {
            ([0, 0, 0], [255; 3])
        } else {
            ([0x1f, 0x2e, 0x2d], [0x6a, 0x84, 0x80])
        };
        self.fill_world(frame, area, back, 1.0);
        let (w, h) = (area.width, area.height);
        let time = if block.awake { self.now } else { 0.0 };
        if let Some(sheet) = self.atlas.sprite("objects/dreamblock/particles") {
            let images = [0, 7, 14].map(|x| piece(sheet, (x, 0), (7, 7)));
            for star in dream_stars(block.seed, w, h) {
                let speed = 0.3 + 0.25 * star.layer as f32;
                let x = (star.at.x + self.camera.x * speed - rect.x as f32).rem_euclid(w as f32);
                let y = (star.at.y + self.camera.y * speed - rect.y as f32).rem_euclid(h as f32);
                if x < 2.0 || y < 2.0 || x >= (w - 2) as f32 || y >= (h - 2) as f32 {
                    continue;
                }
                self.paint(
                    frame,
                    &images[star.image(time * 6.0)],
                    Brush {
                        at: (area.x as f32 + x, area.y as f32 + y),
                        origin: (3.5, 3.5),
                        tint: star.tint(block.awake),
                        ..Brush::default()
                    },
                );
            }
        }
        if block.white > 0.0 {
            self.fill_world(
                frame,
                solids::Rect {
                    height: (h as f32 * block.white_height) as i32,
                    ..area
                },
                [255; 3],
                block.white,
            );
        }

        let whiten = |[r, g, b]: [u8; 3]| {
            [r, g, b, 255].map(|c| {
                let c = f32::from(c) / 255.0;
                c + (1.0 - c) * block.white
            })
        };
        let (x, y) = (area.x, area.y);
        let (right, bottom) = (area.right(), area.bottom());
        let phase = time * 2.0;
        let seed =
            |step: i32| Random::new(block.seed.wrapping_add(step.wrapping_mul(7919))).next_angle();
        let (a, b) = (seed(phase as i32), seed(phase as i32 + 1));
        for (start, dir, len, offset) in [
            ((x, y), vec2(1.0, 0.0), w, 0.0),
            ((right, y), vec2(0.0, 1.0), h, 0.7),
            ((right, bottom), vec2(-1.0, 0.0), w, 1.5),
            ((x, bottom), vec2(0.0, -1.0), h, 2.5),
        ] {
            let origin = vec2(start.0 as f32, start.1 as f32);
            let normal = vec2(dir.y, -dir.x);
            let mut from = origin + dir * 2.0;
            for i in (2..len - 2).step_by(16) {
                let wave = |angle: f32| {
                    let s = angle + offset;
                    ((s + i as f32 / 16.0 + (s * 2.0 + i as f32 / 32.0).sin() * TAU).sin() + 1.0)
                        * 1.5
                };
                let amp = if i + 16 >= len {
                    0.0
                } else {
                    runtime::calc::lerp(wave(a), wave(b), phase.fract())
                };
                let to = origin + dir * (i + 16).min(len - 2) as f32 + normal * amp;
                for inward in [1.0, 2.0] {
                    self.draw_segment(
                        frame,
                        from - normal * inward,
                        to - normal * inward,
                        whiten(back),
                    );
                }
                self.draw_segment(frame, from, to, whiten(edge));
                from = to;
            }
        }
        for x in [x, right - 2] {
            for y in [y, bottom - 2] {
                self.fill_world(frame, solids::Rect::new(x, y, 2, 2), edge, 1.0);
            }
        }
    }
}

// Draw the contour from the combined alpha mask so overlapping tufts have no inner seams.
fn composite_dust(frame: &mut Frame, dust: &Frame, time: f32) {
    for (i, &pixel) in dust.pixels.iter().enumerate() {
        if pixel[3] != 0 {
            runtime::blend(&mut frame.pixels[i], pixel);
            continue;
        }
        let x = i % WIDTH;
        let y = i / WIDTH;
        if x > 0 && dust.pixels[i - 1][3] > 0
            || x + 1 < WIDTH && dust.pixels[i + 1][3] > 0
            || y > 0 && dust.pixels[i - WIDTH][3] > 0
            || y + 1 < HEIGHT && dust.pixels[i + WIDTH][3] > 0
        {
            let noise = (x as f32 * 0.13 + time).sin() + (y as f32 * 0.19 - time).cos();
            let color = if noise > 1.0 {
                [242, 90, 16, 255]
            } else if noise < -1.0 {
                [242, 16, 103, 255]
            } else {
                [255, 0, 0, 255]
            };
            frame.pixels[i] = color;
        }
    }
}

impl Level {
    /// `is_here`: these are of the current room, whose story may move them.
    pub(super) fn draw_dust(
        &self,
        frame: &mut Frame,
        spinners: &[(i32, HazardKind, Point, bool)],
        is_here: bool,
    ) {
        let frames = |name| [0, 1, 2].map(|i| self.atlas.frame(name, i));
        let bases = frames("danger/dustcreature/base");
        let overlays = frames("danger/dustcreature/overlay");
        let eye_sprites = frames("danger/dustcreature/eyes");
        let center_sprite = self.atlas.frame("danger/dustcreature/center", 0);
        let draw = |target: &mut Frame, sprite: Option<&Sprite>, at: Point, scale, angle, tint| {
            if let Some(sprite) = sprite {
                self.paint(
                    target,
                    sprite,
                    Brush {
                        at: (at.x, at.y),
                        origin: (sprite.width as f32 * 0.5, sprite.height as f32 * 0.5),
                        scale: (scale, scale),
                        angle,
                        tint,
                    },
                );
            }
        };
        let mut dust = Frame::default();
        dust.clear([0; 4]);
        let mut eyes = Vec::new();
        let player = self.player.center();
        for &(id, kind, at, _) in spinners {
            let fixed = kind == HazardKind::Spinner;
            let story = match &self.place.story {
                _ if !is_here => self.leaving().and_then(|it| it.resort.as_ref()),
                Some(Story::Resort(story)) => Some(story),
                _ => None,
            };
            let moved = story.filter(|_| fixed).and_then(|story| {
                story.draw_with(|cast| {
                    let it = cast.creatures.iter().find(|it| it.id == id)?;
                    Some((it.position, it.visible, it.scale))
                })
            });
            let (at, visible, scale) = moved.unwrap_or((at, true, 1.0));
            if !visible || scale <= 0.0 {
                continue;
            }
            let mut rng = Random::new(id);
            let mut open = Vec2::ZERO;
            let (x, y) = (at.x as i32, at.y as i32);
            let solid = |dx, dy| {
                self.place
                    .solids
                    .solid_at(solids::Rect::new(x + dx, y + dy, 8, 8))
                    .is_some()
            };
            let expand = |dx: i32, dy: i32| {
                if fixed
                    && (solid(dx - 4, dy - 4)
                        || spinners.iter().any(|&(other, k, p, _)| {
                            other != id
                                && k == HazardKind::Spinner
                                && (p.x - at.x - dx as f32).abs() < 10.0
                                && (p.y - at.y - dy as f32).abs() < 10.0
                        }))
                {
                    5.0
                } else {
                    1.0
                }
            };
            for (dx, dy) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let base = rng.below(3);
                let overlay = rng.below(3);
                let rotation = rng.next_angle() + self.now * 0.5;
                if fixed && solid(dx * 4 - 4, dy * 4 - 4) {
                    continue;
                }
                open += vec2(dx as f32, dy as f32);
                let pos = Point {
                    x: at.x + dx as f32 * FRAC_1_SQRT_2 * scale * expand(dx * 16, dy * 4),
                    y: at.y + dy as f32 * FRAC_1_SQRT_2 * scale * expand(dx * 4, dy * 16),
                };
                draw(&mut dust, bases[base], pos, scale, rotation, [1.0; 4]);
                draw(
                    &mut dust,
                    overlays[overlay],
                    pos,
                    scale,
                    -rotation,
                    [1.0; 4],
                );
            }
            draw(&mut dust, center_sprite, at, scale, self.now, [1.0; 4]);
            if fixed && !rng.chance(0.5) {
                continue;
            }
            let blink = 2.0 + rng.next_f32() * 3.0;
            if (self.now + rng.next_f32() * blink) % blink < 0.12 {
                continue;
            }
            let center = vec2(at.x, at.y);
            let angle = rng.next_angle() + 0.45 * (self.now + id as f32).sin();
            let look = if !fixed || rng.chance(0.3) {
                runtime::calc::safe_normalize(player - center)
            } else {
                vec2(angle.cos(), angle.sin())
            };
            let dir = runtime::calc::safe_normalize(open + look);
            let side = vec2(-dir.y, dir.x);
            let image = rng.below(3);
            for offset in [-3.0, 3.0] {
                let eye = center + (dir * 5.0 + side * offset) * scale;
                eyes.push((eye, image, scale));
            }
        }
        composite_dust(frame, &dust, self.now);
        for (at, image, scale) in eyes {
            draw(
                frame,
                eye_sprites[image],
                Point { x: at.x, y: at.y },
                scale,
                0.0,
                [1.0, 0.0, 0.0, 1.0],
            );
        }
    }
}
