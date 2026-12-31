//! Pictures from between two ticks, for displays faster than the game.
//!
//! The game still runs at 60 ticks a second and knows nothing of this. Before
//! a tick, [`Motion::mark`] notes where everything is. A picture between that
//! place and the current one moves things there, is drawn as usual, and moves
//! them back, so it cannot change what the next tick sees.
//!
//! What has a `moves` method shows its places to a [`Tour`], always in the
//! same order. Animations, light and colours change with the tick, as before.

use std::collections::HashMap;

use crate::maps::Point;
use crate::player::{Vec2, vec2};
use crate::solids::{Actor, Rect};

/// Further than anything moves in a tick: 40 pixels, or 2400 a second. What
/// went further was put there, and must not be seen on the way.
const LEAP: f32 = 40.0;

/// A place that something is drawn at.
pub(crate) trait Place {
    fn at(&self) -> Vec2;
    fn put(&mut self, at: Vec2);
}

impl Place for Vec2 {
    fn at(&self) -> Vec2 {
        *self
    }
    fn put(&mut self, at: Vec2) {
        *self = at;
    }
}

impl Place for Point {
    fn at(&self) -> Vec2 {
        vec2(self.x, self.y)
    }
    fn put(&mut self, at: Vec2) {
        (self.x, self.y) = (at.x, at.y);
    }
}

/// Whole pixels are exact as floats throughout every map.
impl Place for (i32, i32) {
    fn at(&self) -> Vec2 {
        vec2(self.0 as f32, self.1 as f32)
    }
    fn put(&mut self, at: Vec2) {
        *self = (at.x.round() as i32, at.y.round() as i32);
    }
}

impl Place for Rect {
    fn at(&self) -> Vec2 {
        vec2(self.x as f32, self.y as f32)
    }
    fn put(&mut self, at: Vec2) {
        (self.x, self.y) = (at.x.round() as i32, at.y.round() as i32);
    }
}

impl Place for Actor {
    fn at(&self) -> Vec2 {
        self.rect.at()
    }
    fn put(&mut self, at: Vec2) {
        self.rect.put(at);
    }
}

/// What is there, which one of them, and how many there are.
type Key = (&'static str, usize, usize);

pub(crate) struct Tour<'a>(&'a mut dyn FnMut(Key, &mut dyn Place));

impl Tour<'_> {
    pub(crate) fn one(&mut self, name: &'static str, place: &mut dyn Place) {
        self.with_id(name, 0, place);
    }

    /// For things that have a number of their own, which come and go.
    pub(crate) fn with_id(&mut self, name: &'static str, id: usize, place: &mut dyn Place) {
        (self.0)((name, id, 0), place);
    }

    /// For things told apart by their order only. When one goes, the rest skip a
    /// tick of this, rather than take each other's place.
    pub(crate) fn all<'p, P: Place + 'p>(
        &mut self,
        name: &'static str,
        places: impl IntoIterator<Item = &'p mut P>,
    ) {
        let places: Vec<_> = places.into_iter().collect();
        let count = places.len();
        for (index, place) in places.into_iter().enumerate() {
            (self.0)((name, index, count), place);
        }
    }
}

/// Where everything was before a tick.
#[derive(Default)]
pub(crate) struct Motion {
    places: HashMap<Key, Vec2>,
}

impl Motion {
    pub(crate) fn mark(&mut self, moves: impl FnOnce(&mut Tour)) {
        self.places.clear();
        moves(&mut Tour(&mut |key, place| {
            self.places.insert(key, place.at());
        }));
    }

    /// Moves everything to `alpha` of the way from the mark to where it is, from
    /// 0 to 1. Returns where it was, for [`put_back`].
    pub(crate) fn go_between(&self, alpha: f32, moves: impl FnOnce(&mut Tour)) -> Vec<Vec2> {
        let mut now = Vec::with_capacity(self.places.len());
        moves(&mut Tour(&mut |key, place| {
            let at = place.at();
            now.push(at);
            if let Some(&before) = self.places.get(&key) {
                let way = at - before;
                if alpha < 1.0 && way != Vec2::ZERO && way.x.abs() <= LEAP && way.y.abs() <= LEAP {
                    place.put(before + way * alpha);
                }
            }
        }));
        now
    }
}

pub(crate) fn put_back(places: Vec<Vec2>, moves: impl FnOnce(&mut Tour)) {
    let mut places = places.into_iter();
    moves(&mut Tour(&mut |_, place| {
        place.put(places.next().expect("the same places as before"));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn things_go_between_two_ticks_and_back() {
        let (mut near, mut far, mut whole) = (vec2(10.1, 5.0), vec2(0.0, 0.0), (3, 4));
        let mut motion = Motion::default();
        motion.mark(|tour| {
            tour.one("near", &mut near);
            tour.one("far", &mut far);
            tour.one("whole", &mut whole);
        });
        (near, far, whole) = (vec2(13.3, 1.0), vec2(LEAP + 1.0, 0.0), (6, 4));
        let mut new = vec2(7.0, 7.0);
        for (alpha, expected, pixels) in [
            (0.0, vec2(10.1, 5.0), (3, 4)),
            (0.5, vec2(10.1, 5.0) + (near - vec2(10.1, 5.0)) * 0.5, (5, 4)),
            (1.0, near, whole),
        ] {
            let mut places = (near, far, whole, new);
            let mut moves = |tour: &mut Tour| {
                tour.one("near", &mut places.0);
                tour.one("far", &mut places.1);
                tour.one("whole", &mut places.2);
                tour.one("new", &mut places.3);
            };
            let now = motion.go_between(alpha, &mut moves);
            let mut seen = Vec::new();
            moves(&mut Tour(&mut |_, place| seen.push(place.at())));
            // What leapt, and what was not there before, stays where it is.
            assert_eq!(seen, [expected, far, pixels.at(), new], "at {alpha}");
            put_back(now, &mut moves);
            assert_eq!(places, (near, far, whole, new));
        }
        new.x += 1.0;
        assert_eq!(new, vec2(8.0, 7.0));
    }

    #[test]
    fn things_do_not_take_the_place_of_one_that_went() {
        let mut shots = vec![vec2(0.0, 0.0), vec2(9.0, 0.0), vec2(18.0, 0.0)];
        let mut motion = Motion::default();
        motion.mark(|tour| tour.all("shot", &mut shots));
        shots.remove(0);
        let before = shots.clone();
        motion.go_between(0.5, |tour| tour.all("shot", &mut shots));
        assert_eq!(shots, before);
    }
}
