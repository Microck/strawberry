use strawberry_parity::tileset::{Mask, Tilesets, MAX_TILESET_BYTES};

#[test]
fn parses_mask_rules_and_direct_copies_without_losing_variants_or_options() {
    let doc = "\u{feff}<Data>\r\n<!-- local rules -->\n\
        <Tileset path=\"fake-a\" id = \"a\">\n\
        <set mask='X01-111-10x' tiles='0,1;3,4' sprites='swish_1,wave'/>\n\
        <set mask='center' tiles='2,2'/><set mask='padding' tiles='2,3'/>\n\
        </Tileset>\n\
        <Tileset id='b' path='fake/bg' copy='a' ignores='*'>\n\
        <set mask='center' tiles='7,0;7,0'/>\n\
        </Tileset>\n\
        <Tileset id='c' path='fake/c' copy='b' ignores='a,b'/>\n\
        </Data>\n";
    let tiles = Tilesets::decode(doc.as_bytes()).unwrap();
    assert_eq!(tiles.sets[&b'b'].path, "fake/bg");
    assert_eq!(tiles.sets[&b'b'].ignores, "*");
    assert_eq!(tiles.sets[&b'c'].ignores, "a,b");
    let rules: Vec<_> = tiles.rules(b'b').unwrap().collect();
    assert_eq!(rules.len(), 4);
    assert_eq!(rules[0].mask, Mask::Center);
    assert_eq!(rules[0].tiles, [[7, 0], [7, 0]]);
    assert_eq!(
        rules[1].mask,
        Mask::Neighbors([
            None,
            Some(false),
            Some(true),
            Some(true),
            Some(true),
            Some(true),
            Some(true),
            Some(false),
            None,
        ])
    );
    assert_eq!(rules[1].tiles, [[0, 1], [3, 4]]);
    assert_eq!(rules[1].overlays, ["swish_1", "wave"]);
    assert_eq!(rules[2].mask, Mask::Center);
    assert_eq!(rules[3].mask, Mask::Padding);
    assert_eq!(
        tiles.rules(b'c').unwrap().collect::<Vec<_>>(),
        vec![rules[0]]
    );
    assert!(tiles.rules(b'z').is_none());
}

#[test]
fn rejects_partial_invalid_and_untrusted_inputs() {
    for doc in [
        "<Data/>",
        "<Data><!-- incomplete",
        "<!DOCTYPE Data><Data/>",
        "<Data><Tileset id='a' path='../other' copy='b'/></Data>",
        "<Data><Tileset id='a' path='a' copy='b'/></Data>",
        "<Data><Tileset id='a' path='a' copy='b'/><Tileset id='b' path='b' copy='a'/></Data>",
        "<Data><Tileset id='a' id='a' path='a'/></Data>",
        "<Data><Tileset id='a' path='a'><set mask='x02-111-10x' tiles='0,1'/></Tileset></Data>",
        "<Data><Tileset id='a' path='a'><set mask='center' tiles='999,1'/></Tileset></Data>",
        "<Data><Tileset id='a' path='a'><set mask='center' tiles='0,1'/></Data>",
        "<Data><Tileset id='a' path='a'><set mask='center' tiles='0,1'/></Tileset></Data><Data/>",
    ] {
        assert!(Tilesets::decode(doc.as_bytes()).is_err(), "{doc}");
    }
    assert!(Tilesets::decode(&[0xff]).is_err());
    assert!(Tilesets::decode(&vec![b' '; MAX_TILESET_BYTES + 1]).is_err());
}

#[test]
fn preview_chooses_specific_edges_and_distinguishes_padding_from_center() {
    let rules = Tilesets::decode(
        br#"<Data><Tileset id="a" path="a" ignores="*">
        <set mask="xxx-x1x-xxx" tiles="1,0"/>
        <set mask="xxx-x10-xxx" tiles="2,0"/>
        <set mask="center" tiles="3,0"/>
        <set mask="padding" tiles="4,0"/>
        </Tileset></Data>"#,
    )
    .unwrap();
    assert_eq!(
        rules.preview_tile(b'a', 0, 0, |x, y| Some(if (x, y) == (1, 0) {
            b'b'
        } else {
            b'a'
        })),
        Some([2, 0])
    );
    assert_eq!(
        rules.preview_tile(b'a', 0, 0, |x, y| ((x, y) != (2, 0)).then_some(b'a')),
        Some([4, 0])
    );
    assert_eq!(
        rules.preview_tile(b'a', 0, 0, |_, _| Some(b'a')),
        Some([3, 0])
    );
}
