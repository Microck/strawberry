use strawberry_parity::{
    map::{Node, Value},
    terrain::RoomTerrain,
};

fn room(width: i32, height: i32, tiles: Option<&str>) -> Node<'_> {
    Node {
        name: "level",
        attributes: vec![("width", Value::Int(width)), ("height", Value::Int(height))],
        children: tiles
            .map(|s| Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text(s.into()))],
                children: vec![],
            })
            .into_iter()
            .collect(),
    }
}

#[test]
fn authored_tiles_keep_ragged_rows_and_round_up_partial_dimensions() {
    let t = RoomTerrain::from_room(&room(17, 17, Some("01a\r\n1\r\n\r\n"))).unwrap();
    assert_eq!(t.dimensions(), (3, 3));
    assert!(!t.tile_is_solid(0, 0));
    assert!(t.tile_is_solid(1, 0));
    assert!(t.tile_is_solid(2, 0));
    assert!(t.tile_is_solid(0, 1));
    assert!(!t.tile_is_solid(1, 1));
    assert!(!t.tile_is_solid(0, 2));
}

#[test]
fn overlap_is_half_open_and_outside_grid_is_empty() {
    let t = RoomTerrain::from_room(&room(16, 16, Some("00\n01"))).unwrap();
    assert!(!t.overlaps(0, 0, 8, 8));
    assert!(!t.overlaps(-100, 8, 8, 17));
    assert!(!t.overlaps(16, 8, 17, 10));
    assert!(!t.overlaps(8, 8, 8, 10));
    assert!(t.overlaps(7, 7, 9, 9));
    assert!(t.overlaps(15, 15, 16, 16));
    assert!(t.overlaps(i32::MIN, i32::MIN, i32::MAX, i32::MAX));
}

#[test]
fn missing_layer_and_missing_text_are_empty() {
    let mut r = room(8, 8, None);
    assert!(!RoomTerrain::from_room(&r).unwrap().tile_is_solid(0, 0));
    r.children = room(8, 8, Some("a")).children;
    r.children[0].attributes.clear();
    assert!(!RoomTerrain::from_room(&r).unwrap().tile_is_solid(0, 0));
}

#[test]
fn malformed_layers_do_not_overflow_or_spill_into_neighbors() {
    assert!(RoomTerrain::from_room(&room(0, 8, None)).is_err());
    assert!(RoomTerrain::from_room(&room(i32::MAX, i32::MAX, None)).is_err());
    for text in ["00", "0\n0", "é", " "] {
        assert!(
            RoomTerrain::from_room(&room(8, 8, Some(text))).is_err(),
            "{text:?}"
        );
    }
    let mut r = room(8, 8, Some("1"));
    r.children.push(room(8, 8, Some("0")).children.remove(0));
    assert!(RoomTerrain::from_room(&r).is_err());
}

#[test]
fn sweep_against_authored_terrain_stops_with_edges_touching() {
    use strawberry_parity::movement::{AxisMove, PixelAxis};
    let t = RoomTerrain::from_room(&room(24, 16, Some("001\n111"))).unwrap();
    let mut x = PixelAxis::from_snapshot(5, 0.125).unwrap();
    // An eight-pixel-wide actor stands on the floor, then runs into the wall.
    assert!(t.overlaps(1, 1, 9, 9));
    assert!(!t.overlaps(1, 0, 9, 8));
    assert_eq!(
        x.advance_until_blocked(18.0, |p| t.overlaps(p - 4, 0, p + 4, 8)),
        Some(AxisMove {
            moved: 7,
            blocked: true,
        })
    );
    assert_eq!(x.position(), 12);
    assert!(!t.overlaps(8, 0, 16, 8));
    assert_eq!(x.remainder().to_bits(), 0.0_f32.to_bits());
}

#[test]
fn material_codes_are_preserved_and_background_never_collides() {
    use strawberry_parity::terrain::RoomTiles;

    let mut r = room(16, 8, Some("0a"));
    r.children.push(Node {
        name: "bg",
        attributes: vec![("innerText", Value::Text("b3".into()))],
        children: vec![],
    });
    let front = RoomTerrain::from_room(&r).unwrap();
    let back = RoomTiles::background(&r).unwrap();
    assert_eq!(front.material(0, 0), None);
    assert_eq!(front.material(1, 0), Some(b'a'));
    assert_eq!(back.material(0, 0), Some(b'b'));
    assert_eq!(back.material(1, 0), Some(b'3'));
    assert_eq!(back.material(-1, 0), None);
    assert!(!front.overlaps(0, 0, 8, 8));
    r.children[1].attributes[0].1 = Value::Text("bbb".into());
    assert!(RoomTiles::background(&r).is_err());
    assert_eq!(RoomTerrain::from_room(&r).unwrap(), front);
}
