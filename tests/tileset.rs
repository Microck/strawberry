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

fn reason(doc: &str) -> &'static str {
    Tilesets::decode(doc.as_bytes()).unwrap_err().0
}

/// One tileset `a` holding the given `<set .../>` rule.
fn with_rule(set: &str) -> String {
    format!("<Data><Tileset id='a' path='a'>{set}</Tileset></Data>")
}

#[test]
fn pins_root_tag_and_attribute_syntax_errors() {
    for (doc, expected) in [
        ("", "missing tileset root"),
        ("<!-- only a comment -->", "missing tileset root"),
        ("<Other/>", "invalid tileset root"),
        ("<Data id='x'></Data>", "invalid tileset root"),
        ("<Data>", "unclosed tileset root"),
        ("<Data></Data>", "trailing or empty tileset data"),
        ("<Data", "expected XML tag"),
        ("<Data></Data/>", "invalid XML tag"),
        ("<Data foo>", "expected XML attribute"),
        (
            "<Data><Tileset id=a path='a'/></Data>",
            "expected quoted XML value",
        ),
        ("<Data><Tileset id=\"a/></Data>", "unterminated XML value"),
        (
            "<Data><Tileset id='a'path='a'/></Data>",
            "invalid or duplicate XML attribute",
        ),
        (
            "<Data><Tileset id='a' path='a&b'/></Data>",
            "invalid or duplicate XML attribute",
        ),
        (
            "<Data><Tileset id='a' p.th='a'/></Data>",
            "invalid or duplicate XML attribute",
        ),
    ] {
        assert_eq!(reason(doc), expected, "{doc}");
    }
}

#[test]
fn pins_tileset_entry_and_identifier_errors() {
    for (doc, expected) in [
        ("<Data><Tileset id='ab' path='a'/></Data>", "invalid tile identifier"),
        ("<Data><Tileset id='0' path='a'/></Data>", "invalid tile identifier"),
        ("<Data><Tileset id='!' path='a'/></Data>", "invalid tile identifier"),
        ("<Data><Tileset id='' path='a'/></Data>", "invalid tile identifier"),
        ("<Data><Tileset id='a' path='a' copy='bc'/></Data>", "invalid tile identifier"),
        ("<Data><Tileset id='a' path='a' extra='x'/></Data>", "invalid tileset entry"),
        ("<Data><Tileset path='a'/></Data>", "invalid tileset entry"),
        ("<Data><Tileset id='a'/></Data>", "invalid tileset entry"),
        ("<Data><Tileset id='a' path='a//b' copy='a'/></Data>", "invalid tileset entry"),
        ("<Data><Tileset id='a' path='a'/></Data>", "invalid tileset entry"),
        ("<Data><Rule id='a' path='a'/></Data>", "invalid tileset entry"),
        (
            "<Data><Tileset id='a' path='a' ignores='a,bc'><set mask='center' tiles='0,0'/></Tileset></Data>",
            "invalid tileset entry",
        ),
        (
            "<Data><Tileset id='a' path='a'><rule mask='center' tiles='0,0'/></Tileset></Data>",
            "invalid tileset entry",
        ),
    ] {
        assert_eq!(reason(doc), expected, "{doc}");
    }
}

#[test]
fn pins_mask_and_rule_errors() {
    for (set, expected) in [
        (
            "<set mask='x01-111' tiles='0,0'/>",
            "invalid tile mask shape",
        ),
        (
            "<set mask='x01_111_10x' tiles='0,0'/>",
            "invalid tile mask shape",
        ),
        (
            "<set mask='x01-111-10x-' tiles='0,0'/>",
            "invalid tile mask shape",
        ),
        (
            "<set mask='Center' tiles='0,0'/>",
            "invalid tile mask shape",
        ),
        (
            "<set mask='x01-121-10x' tiles='0,0'/>",
            "invalid tile mask cell",
        ),
        (
            "<set mask='x01-1 1-10x' tiles='0,0'/>",
            "invalid tile mask cell",
        ),
        (
            "<set mask='center' tiles='0,0' extra='1'/>",
            "invalid tile rule",
        ),
        ("<set mask='center'/>", "invalid tile rule"),
        ("<set tiles='0,0'/>", "invalid tile rule"),
        ("<set mask='center' tiles='a,0'/>", "invalid tile rule"),
        ("<set mask='center' tiles='0'/>", "invalid tile rule"),
        ("<set mask='center' tiles='0,0;'/>", "invalid tile rule"),
        ("<set mask='center' tiles='1,2,3'/>", "invalid tile rule"),
        ("<set mask='center' tiles='-1,0'/>", "invalid tile rule"),
        ("<set mask='center' tiles='256,0'/>", "invalid tile rule"),
        (
            "<set mask='center' tiles='0,0' sprites='ok,bad name'/>",
            "invalid tile rule",
        ),
        (
            "<set mask='center' tiles='0,0' sprites=''/>",
            "invalid tile rule",
        ),
    ] {
        assert_eq!(reason(&with_rule(set)), expected, "{set}");
    }
    // The largest single-byte coordinate still decodes.
    let doc = with_rule("<set mask='center' tiles='255,255'/>");
    let tiles = Tilesets::decode(doc.as_bytes()).unwrap();
    assert_eq!(
        tiles.rules(b'a').unwrap().next().unwrap().tiles,
        [[255, 255]]
    );
}
