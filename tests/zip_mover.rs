use strawberry_parity::{
    map::{Node, Value},
    zip_mover::{ZipMotor, ZipTrack},
};

fn track() -> ZipTrack {
    ZipTrack {
        start: [-10, 4],
        end: [90, -16],
        size: [8, 24],
    }
}

#[test]
fn waits_for_a_rider_then_finishes_even_if_the_rider_leaves() {
    let path = track();
    let mut mover = ZipMotor::new(path);
    for _ in 0..100 {
        mover.step(false);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(true);
    for _ in 0..6 {
        mover.step(false);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(false);
    assert!(mover.position()[0] > -10.0);
    for _ in 0..29 {
        mover.step(false);
    }
    assert_eq!(mover.position(), [90.0, -16.0]);
    for _ in 0..31 {
        mover.step(false);
        assert_eq!(mover.position(), [90.0, -16.0]);
    }
    mover.step(false);
    assert!(mover.position()[0] < 90.0);
    for _ in 0..119 {
        mover.step(false);
    }
    assert_eq!(mover.position(), [-10.0, 4.0]);

    // A rider standing at home will trigger another complete trip.
    for _ in 0..38 {
        mover.step(true);
        assert_eq!(mover.position(), [-10.0, 4.0]);
    }
    mover.step(true);
    assert!(mover.position()[0] > -10.0);
}

#[test]
fn reads_room_local_dimensions_and_rejects_multiple_targets() {
    let target = || Node {
        name: "node",
        attributes: vec![("x", Value::Short(90)), ("y", Value::Short(-16))],
        children: vec![],
    };
    let mut room = Node {
        name: "level",
        attributes: vec![("x", Value::Int(1234))],
        children: vec![Node {
            name: "entities",
            attributes: vec![],
            children: vec![Node {
                name: "zipMover",
                attributes: vec![
                    ("x", Value::Short(-10)),
                    ("y", Value::Byte(4)),
                    ("width", Value::Byte(8)),
                    ("height", Value::Byte(24)),
                ],
                children: vec![target()],
            }],
        }],
    };
    assert_eq!(ZipTrack::from_room(&room).unwrap(), vec![track()]);
    room.children[0].children[0].children.push(target());
    assert!(ZipTrack::from_room(&room).is_err());
}
