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
