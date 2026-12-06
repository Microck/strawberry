use strawberry_parity::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    movement::PixelAxis,
    spikes::SpikeField,
    vertical::NormalVertical,
};

fn field(name: &'static str) -> SpikeField {
    let room = Node {
        name: "level",
        attributes: vec![("x", Value::Short(-16)), ("y", Value::Short(-32))],
        children: vec![Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name,
                attributes: vec![("x", Value::Byte(32)), ("y", Value::Byte(56))],
                children: vec![],
            }],
        }],
    };
    SpikeField::from_room(&room).unwrap()
}

fn hurt(x: i32, y: i32, vx: f32, vy: f32) -> NormalLocomotion {
    NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: vx,
        vertical: NormalVertical::new(PixelAxis::new(y), vy),
    }
}

#[test]
fn upward_spikes_only_touch_from_above_with_downward_or_zero_speed() {
    let f = field("spikesUp");
    assert!(!f.touches(hurt(16, 23, 0.0, 40.0), false));
    assert!(f.touches(hurt(16, 24, 0.0, 0.0), false));
    assert!(f.touches(hurt(16, 26, 0.0, 40.0), false));
    assert!(!f.touches(hurt(16, 27, 0.0, 40.0), false));
    assert!(!f.touches(hurt(16, 24, 0.0, -40.0), false));
    assert!(!f.touches(hurt(12, 24, 0.0, 40.0), false));
}

#[test]
fn side_and_ceiling_strips_respect_direction_and_hurtbox_height() {
    let left = field("spikesLeft");
    let right = field("spikesRight");
    let down = field("spikesDown");
    assert!(left.touches(hurt(10, 30, 50.0, 0.0), false));
    assert!(!left.touches(hurt(10, 30, -50.0, 0.0), false));
    assert!(!right.touches(hurt(23, 30, -50.0, 0.0), false));
    assert!(right.touches(hurt(22, 30, -50.0, 0.0), false));
    assert!(!right.touches(hurt(22, 30, 50.0, 0.0), false));
    assert!(down.touches(hurt(20, 35, 0.0, -40.0), false));
    assert!(!down.touches(hurt(20, 35, 0.0, -40.0), true));
    assert!(!down.touches(hurt(20, 35, 0.0, 40.0), false));
    assert!(!field("triggerSpikesUp").touches(hurt(16, 24, 0.0, 40.0), false));
}
