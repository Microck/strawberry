use strawberry_parity::dialogue::{
    plan_portrait_dialogue, tokenize_section, DialogueToken, PortraitStep,
};

#[test]
fn selects_a_local_section_and_preserves_cue_order_without_evaluating_markup() {
    use DialogueToken::{Cue, LineEnd, Markup, Portrait, Text};
    let text = "\u{feff}OTHER = unrelated\r\n\
        SCENE_A=\r\n\
        # comment\r\n\
        [LUNA left neutral]\r\n\
        Café{n}and snow. {trigger 4 step}\r\n\
        {silent_trigger 1 light}{anchor bottom}\r\n\
        SCENE_B = not included";
    assert_eq!(
        tokenize_section(text.as_bytes(), "scene_a").unwrap(),
        [
            Portrait("LUNA left neutral"),
            LineEnd,
            Text("Café"),
            Markup("n"),
            Text("and snow. "),
            Cue {
                id: 4,
                silent: false
            },
            LineEnd,
            Cue {
                id: 1,
                silent: true
            },
            Markup("anchor bottom"),
            LineEnd,
        ],
    );
}

#[test]
fn rejects_missing_duplicate_broken_and_large_sections() {
    for doc in [
        "OTHER=plain",
        "ONE=left\nOne=right",
        "ONE={trigger missing}",
        "ONE={trigger +1}",
        "ONE={trigger 999999}",
        "ONE={nested {example}}",
        "ONE={unclosed",
        "ONE=[unclosed",
    ] {
        assert!(tokenize_section(doc.as_bytes(), "ONE").is_err(), "{doc}");
    }
    assert!(tokenize_section(&[0xff], "ONE").is_err());
    let large = format!("ONE={}", "x".repeat(65_536));
    assert!(tokenize_section(large.as_bytes(), "ONE").is_err());
}

#[test]
fn inline_first_line_and_physical_blank_line_stay_distinct() {
    assert_eq!(
        tokenize_section(b"A= first\n\n second\nB=other", "A").unwrap(),
        [
            DialogueToken::Text("first"),
            DialogueToken::LineEnd,
            DialogueToken::LineEnd,
            DialogueToken::Text("second"),
            DialogueToken::LineEnd,
        ],
    );
}

#[test]
fn groups_speaker_pages_around_standalone_cues_without_evaluating_directives() {
    let doc = b"A={anchor top}\n\n[Ada left] Hello{n}there.\n\n{trigger 2 wave}\n\n[Bo right] Hi.\n{silent_trigger 3 light}";
    let plan = plan_portrait_dialogue(doc, "A").unwrap();
    assert_eq!(plan.opening_markup, ["anchor top"]);
    assert_eq!(
        plan.steps,
        [
            PortraitStep::Page {
                portrait: "Ada left",
                tokens: vec![
                    DialogueToken::Text("Hello"),
                    DialogueToken::Markup("n"),
                    DialogueToken::Text("there.")
                ],
            },
            PortraitStep::Cue {
                id: 2,
                silent: false
            },
            PortraitStep::Page {
                portrait: "Bo right",
                tokens: vec![DialogueToken::Text("Hi.")]
            },
            PortraitStep::Cue {
                id: 3,
                silent: true
            },
        ]
    );
}

#[test]
fn rejects_dialogue_layouts_that_need_a_different_planner() {
    for doc in [
        "A=Text without a portrait.",
        "A=[Ada]\n\n[Bo] Hello",
        "A=[Ada] Hello{trigger 2 wave}",
        "A=[Ada] Hello\n{trigger 2 wave} and more",
        "A=[Ada] Hello\n{trigger 2 wave}{trigger 3 wave again}",
        "A=[Ada] Hello\n{trigger 2 wave}\nMore without a portrait",
    ] {
        assert!(
            plan_portrait_dialogue(doc.as_bytes(), "A").is_err(),
            "{doc}"
        );
    }
}
