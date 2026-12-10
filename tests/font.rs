use strawberry_parity::font::{BitmapFont, GlyphMetrics};

const FONT: &str = r#"<?xml version="1.0"?>
<font>
    <info face="Fixture" size="16"/>
    <common pages="1" scaleW="64" lineHeight="18" scaleH="64"/>
    <pages>
        <page id="0" file="fixture_0.png"/>
    </pages>
    <chars count="3">
        <char id="65" x="1" y="2" width="7" height="9" xoffset="-2" yoffset="3" xadvance="9" page="0"/>
        <char id="86" x="10" y="2" width="8" height="9" xoffset="0" yoffset="3" xadvance="10" page="0"/>
        <char id="32" x="0" y="0" width="0" height="0" xoffset="0" yoffset="0" xadvance="4" page="0"/>
    </chars>
    <kernings count="1">
        <kerning first="65" second="86" amount="-2"/>
    </kernings>
</font>
"#;

#[test]
fn reads_local_glyph_rectangles_and_measures_lines_with_kerning() {
    let font = BitmapFont::from_xml(FONT.as_bytes()).unwrap();
    assert_eq!(font.size, 16);
    assert_eq!(font.line_height, 18);
    assert_eq!(font.page_size, [64, 64]);
    assert_eq!(font.pages().collect::<Vec<_>>(), ["fixture_0.png"]);
    assert_eq!(
        font.glyph('A'),
        Some(GlyphMetrics {
            rect: [1, 2, 7, 9],
            offset: [-2, 3],
            advance: 9,
            page: 0
        })
    );
    assert_eq!(font.glyph('雪'), None);
    assert_eq!(font.kerning('A', 'V'), -2);
    assert_eq!(font.measure("AV\nA V"), [23, 36]);
    assert_eq!(font.measure("AV\n"), [17, 36]);
    assert_eq!(font.measure(""), [0, 0]);
    assert_eq!(font.measure("A雪V"), [19, 18]);
}

#[test]
fn rejects_broken_metrics_without_opening_page_files() {
    for s in [
        FONT.replace("fixture_0.png", "../fixture_0.png"),
        FONT.replace("fixture_0.png", "file%20name.png"),
        FONT.replace("x=\"1\"", "x=\"63\""),
        FONT.replace("first=\"65\"", "first=\"67\""),
        FONT.replace("id=\"86\"", "id=\"65\""),
        FONT.replace("count=\"3\"", "count=\"three\""),
        FONT.replace("page=\"0\"", "page=\"42\""),
        FONT.replace("lineHeight=\"18\"", "lineHeight=\"0\""),
        FONT.replace("</font>", ""),
        FONT.replace("size=\"16\"", "size=\"16\" size=\"16\""),
        FONT.replace("<font>", "<!DOCTYPE font>\n<font>"),
    ] {
        assert!(BitmapFont::from_xml(s.as_bytes()).is_err());
    }
    assert!(BitmapFont::from_xml(&[0xFF]).is_err());
}

#[test]
fn advisory_count_does_not_drop_appended_glyphs() {
    let updated = FONT.replace("count=\"3\"", "count=\"2\"");
    let font = BitmapFont::from_xml(updated.as_bytes()).unwrap();
    assert_eq!(font.measure("A V"), [23, 18]);
}

const STRAWBERRY: char = '\u{1F353}';
const STRAWBERRY_GLYPH: &str = r#"        <char id="127827" x="20" y="2" width="11" height="10" xoffset="1" yoffset="2" xadvance="12" page="0"/>"#;

fn with_glyph(line: &str) -> String {
    FONT.replace("count=\"3\"", "count=\"4\"")
        .replace("    </chars>", &format!("{line}\n    </chars>"))
}

#[test]
fn reads_supplementary_plane_glyphs_by_full_scalar_value() {
    let font = BitmapFont::from_xml(with_glyph(STRAWBERRY_GLYPH).as_bytes()).unwrap();
    assert_eq!(
        font.glyph(STRAWBERRY),
        Some(GlyphMetrics {
            rect: [20, 2, 11, 10],
            offset: [1, 2],
            advance: 12,
            page: 0
        })
    );
    // The id must not be truncated to its low 16 bits or matched to a neighbour.
    assert_eq!(font.glyph('\u{F353}'), None);
    assert_eq!(font.glyph('\u{1F354}'), None);
    assert_eq!(font.measure("\u{1F353}"), [12, 18]);
    assert_eq!(font.measure("\u{1F353}\u{1F353}"), [24, 18]);
    assert_eq!(font.measure("A\u{1F353}V"), [31, 18]);
    assert_eq!(font.measure("\u{1F353}\nAV"), [17, 36]);
    assert_eq!(font.measure("\u{1F354}A"), [9, 18]);
}

#[test]
fn rejects_glyph_ids_that_are_not_unicode_scalar_values() {
    // Both UTF-16 surrogate halves of U+1F353, then values past U+10FFFF.
    for id in ["55357", "57171", "1114112", "4294967295"] {
        let line = STRAWBERRY_GLYPH.replace("127827", id);
        assert!(BitmapFont::from_xml(with_glyph(&line).as_bytes()).is_err());
    }
    let kerned = with_glyph(STRAWBERRY_GLYPH).replace("first=\"65\"", "first=\"55357\"");
    assert!(BitmapFont::from_xml(kerned.as_bytes()).is_err());
}
