use strawberry_parity::atlas::{Atlas, SpriteRect, Texture};

fn texture(w: u32, h: u32, alpha: u8, runs: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(w.to_le_bytes());
    bytes.extend(h.to_le_bytes());
    bytes.push(alpha);
    bytes.extend(runs);
    bytes
}

#[test]
fn alpha_and_opaque_runs_decode_channel_order_and_crop() {
    let alpha = texture(3, 2, 1, &[1, 0, 2, 111, 5, 9, 13, 3, 200, 30, 20, 10]);
    let img = Texture::decode(&alpha).unwrap();
    assert_eq!(
        img.pixels,
        [
            [0, 0, 0, 0],
            [13, 9, 5, 111],
            [13, 9, 5, 111],
            [10, 20, 30, 200],
            [10, 20, 30, 200],
            [10, 20, 30, 200]
        ]
    );
    let rect = SpriteRect {
        x: 1,
        y: 0,
        width: 2,
        height: 2,
    };
    let crop = img.region(rect).unwrap().collect::<Vec<_>>();
    assert_eq!(crop, &[&[[13, 9, 5, 111]; 2], &[[10, 20, 30, 200]; 2]]);
    assert!(img.region(SpriteRect { x: 2, ..rect }).is_none());
    let opaque = Texture::decode(&texture(2, 1, 0, &[2, 5, 9, 13])).unwrap();
    assert_eq!(opaque.pixels, [[13, 9, 5, 255], [13, 9, 5, 255]]);
}

#[test]
fn texture_malformed_runs_never_read_past_input_or_expand_past_extent() {
    let good = texture(2, 1, 1, &[2, 255, 1, 2, 3]);
    for n in 0..good.len() {
        assert!(Texture::decode(&good[..n]).is_err());
    }
    assert!(Texture::decode(&texture(0, 1, 1, &[])).is_err());
    assert!(Texture::decode(&texture(u32::MAX, u32::MAX, 1, &[])).is_err());
    assert!(Texture::decode(&texture(2, 1, 2, &[2, 0])).is_err());
    assert!(Texture::decode(&texture(2, 1, 1, &[3, 0])).is_err());
    assert!(Texture::decode(&texture(2, 1, 1, &[0, 0, 2, 0])).is_err());
    assert!(Texture::decode(&texture(2, 1, 1, &[2, 0, 60])).is_err());
}

fn string(out: &mut Vec<u8>, s: &str) {
    assert!(s.len() < 128);
    out.push(s.len() as u8);
    out.extend(s.as_bytes());
}

fn meta(page: &str, names: &[&str]) -> Vec<u8> {
    let mut out = 5_u32.to_le_bytes().to_vec();
    string(&mut out, "synthetic");
    out.extend(0_u32.to_le_bytes());
    out.extend(1_i16.to_le_bytes());
    string(&mut out, page);
    out.extend((names.len() as i16).to_le_bytes());
    for name in names {
        string(&mut out, name);
        for item in [1i16, 2, 3, 4, -2, 1, 8, 9] {
            out.extend(item.to_le_bytes());
        }
    }
    out
}

#[test]
fn metadata_tracks_crop_offsets_and_links() {
    let mut bytes = meta("page0", &["actor\\idle"]);
    string(&mut bytes, "LINKS");
    bytes.extend(1_i16.to_le_bytes());
    string(&mut bytes, "idle");
    string(&mut bytes, "actor/idle");
    let a = Atlas::decode(&bytes).unwrap();
    let s = a.sprites["actor/idle"];
    assert_eq!(a.page_stems, ["page0"]);
    assert_eq!(a.links["idle"], "actor/idle");
    assert_eq!(s.page, 0);
    assert_eq!(
        s.rect,
        SpriteRect {
            x: 1,
            y: 2,
            width: 3,
            height: 4
        }
    );
    assert_eq!(s.draw_offset, [2, -1]);
    assert_eq!(s.untrimmed_size, [8, 9]);
}

#[test]
fn unsafe_page_names_and_ambiguous_sprites_are_rejected() {
    assert!(Atlas::decode(&meta("../other", &["frame"])).is_err());
    assert!(Atlas::decode(&meta("page", &["a\\b", "a/b"])).is_err());
    let good = meta("page", &["frame"]);
    for i in 0..good.len() {
        assert!(Atlas::decode(&good[..i]).is_err());
    }
}

const GEOMETRY: [i16; 8] = [1, 2, 3, 4, -2, 1, 8, 9];

fn meta_with(version: u32, page: &str, sprites: &[(&str, [i16; 8])]) -> Vec<u8> {
    let mut out = version.to_le_bytes().to_vec();
    string(&mut out, "synthetic");
    out.extend(0_u32.to_le_bytes());
    out.extend(1_i16.to_le_bytes());
    string(&mut out, page);
    out.extend((sprites.len() as i16).to_le_bytes());
    for (name, geometry) in sprites {
        string(&mut out, name);
        for item in geometry {
            out.extend(item.to_le_bytes());
        }
    }
    out
}

fn links(mut out: Vec<u8>, extension: &str, pairs: &[(&str, &str)]) -> Vec<u8> {
    string(&mut out, extension);
    out.extend((pairs.len() as i16).to_le_bytes());
    for (alias, target) in pairs {
        string(&mut out, alias);
        string(&mut out, target);
    }
    out
}

fn message(bytes: &[u8]) -> &'static str {
    Atlas::decode(bytes).unwrap_err().message
}

#[test]
fn rejects_other_metadata_versions_and_non_stem_page_names() {
    let frame = [("frame", GEOMETRY)];
    assert!(Atlas::decode(&meta_with(5, "page_0-a", &frame)).is_ok());
    for version in [0, 4, 6, u32::MAX] {
        assert_eq!(
            message(&meta_with(version, "page", &frame)),
            "unsupported atlas metadata version",
            "version {version}"
        );
    }
    for page in ["", "page.png", "page 0", "a/b", "a\\b", "p\u{e9}ge"] {
        assert_eq!(
            message(&meta_with(5, page, &frame)),
            "invalid atlas page stem",
            "page {page:?}"
        );
    }
}

#[test]
fn rejects_non_positive_sprite_geometry_and_duplicate_keys() {
    let mut bad = Vec::new();
    for (index, value) in [(0, -1), (1, -1), (2, 0), (2, -3), (3, 0), (6, 0), (7, -9)] {
        let mut geometry = GEOMETRY;
        geometry[index] = value;
        bad.push(("frame", geometry));
    }
    bad.push(("", GEOMETRY));
    for sprite in bad {
        assert_eq!(
            message(&meta_with(5, "page", &[sprite])),
            "invalid sprite geometry",
            "{sprite:?}"
        );
    }
    // Zero origin and any signed draw offset are still valid.
    let mut edge = GEOMETRY;
    edge[0] = 0;
    edge[1] = 0;
    edge[4] = i16::MIN + 1;
    edge[5] = i16::MAX;
    let atlas = Atlas::decode(&meta_with(5, "page", &[("frame", edge)])).unwrap();
    assert_eq!(atlas.sprites["frame"].draw_offset, [32767, -32767]);
    assert_eq!(
        message(&meta_with(
            5,
            "page",
            &[("frame", GEOMETRY), ("frame", GEOMETRY)]
        )),
        "duplicate sprite key"
    );
}

#[test]
fn rejects_unknown_extensions_bad_links_and_trailing_bytes() {
    let base = || meta_with(5, "page", &[("frame", GEOMETRY)]);
    let good = links(base(), "LINKS", &[("a", "frame"), ("b", "frame")]);
    assert_eq!(Atlas::decode(&good).unwrap().links.len(), 2);
    for extension in ["LINKZ", "links", ""] {
        assert_eq!(
            message(&links(base(), extension, &[])),
            "unknown atlas extension",
            "{extension:?}"
        );
    }
    for pairs in [
        &[("", "frame")][..],
        &[("a", "")],
        &[("a", "frame"), ("a", "frame")],
    ] {
        assert_eq!(
            message(&links(base(), "LINKS", pairs)),
            "invalid atlas link",
            "{pairs:?}"
        );
    }
    let mut trailing = good;
    trailing.push(0);
    assert_eq!(message(&trailing), "trailing atlas metadata");
}
