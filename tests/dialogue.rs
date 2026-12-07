use strawberry_parity::dialogue::{
    compile_reveal_page, plan_portrait_dialogue, tokenize_section, DialogueToken, PortraitStep,
    RevealClock, RevealFrame, RevealPart,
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

#[test]
fn compiles_reveal_pauses_inline_style_and_local_substitutions() {
    let doc = b"TITLE={# ff0000}Ice{#}\nA=[Ada] Hi,{n}{>> 0.5}{~}{+TITLE}{/~}{>>}{0.2} Mr\\. Z!";
    let plan = plan_portrait_dialogue(doc, "A").unwrap();
    let PortraitStep::Page { tokens, .. } = &plan.steps[0] else {
        panic!("expected page");
    };
    let parts = compile_reveal_page(doc, tokens).unwrap();
    let glyph = |character, delay, wave, color| RevealPart::Glyph {
        character,
        delay,
        wave,
        color,
    };
    assert_eq!(
        parts,
        [
            glyph('H', 0.01, false, None),
            glyph('i', 0.01, false, None),
            glyph(',', 0.01 + 0.15, false, None),
            RevealPart::LineBreak,
            glyph('I', 0.02, true, Some([255, 0, 0])),
            glyph('c', 0.02, true, Some([255, 0, 0])),
            glyph('e', 0.02, true, Some([255, 0, 0])),
            RevealPart::Pause(0.2),
            glyph(' ', 0.01, false, None),
            glyph('M', 0.01, false, None),
            glyph('r', 0.01, false, None),
            glyph('.', 0.01, false, None),
            glyph(' ', 0.01, false, None),
            glyph('Z', 0.01, false, None),
            glyph('!', 0.01 + 0.3, false, None),
        ]
    );
}

#[test]
fn rejects_unknown_directives_and_nested_substitutions() {
    for doc in [
        "A=[Ada] {>> NaN}Hi",
        "A=[Ada] {>> 0}Hi",
        "A=[Ada] {# GGGGGG}Hi",
        "A=[Ada] {unknown}Hi",
        "A=[Ada] {+MISSING}",
        "A=[Ada] {+TITLE}\nTITLE={+TITLE}",
        "A=[Ada] {+TITLE}\nTITLE=two\nlines",
    ] {
        let plan = plan_portrait_dialogue(doc.as_bytes(), "A").unwrap();
        let PortraitStep::Page { tokens, .. } = &plan.steps[0] else {
            panic!("expected page");
        };
        assert!(
            compile_reveal_page(doc.as_bytes(), tokens).is_err(),
            "{doc}"
        );
    }
}

#[test]
fn reveal_batches_short_glyphs_and_waits_until_the_update_after_expiry() {
    let glyph = |character| RevealPart::Glyph {
        character,
        delay: 0.01,
        wave: false,
        color: None,
    };
    let parts = [
        glyph('a'),
        glyph('b'),
        RevealPart::Pause(0.033333335),
        RevealPart::LineBreak,
        glyph('c'),
    ];
    let mut reveal = RevealClock::new(&parts).unwrap();
    assert_eq!(reveal.advance(0.0), RevealFrame::default());
    let frames: Vec<_> = (0..7).map(|_| reveal.advance(0.0166667)).collect();
    assert_eq!(
        frames.iter().map(|f| f.glyphs_visible).collect::<Vec<_>>(),
        [2, 2, 2, 2, 2, 2, 3]
    );
    assert_eq!(
        frames.iter().map(|f| f.parts_processed).collect::<Vec<_>>(),
        [2, 2, 2, 3, 3, 3, 5]
    );
    assert!(frames[..6].iter().all(|f| !f.complete));
    assert!(frames[6].complete);
    assert_eq!(reveal.advance(0.0166667), frames[6]);
    assert!(RevealClock::new(&[RevealPart::Pause(f32::NAN)]).is_err());
}

#[test]
fn authored_line_continuations_keep_the_portrait_and_use_new_pages() {
    use strawberry_parity::dialogue::{plan_portrait_dialogue, PortraitStep};
    let doc = b"INTRO=\n {anchor top}\n [BADELINE left normal]\n First.\n Second{n}still second.\n {trigger 0 Turn}\n [MADELINE right sad]\n Third.\n";
    let p = plan_portrait_dialogue(doc, "INTRO").unwrap();
    assert_eq!(p.opening_markup, ["anchor top"]);
    assert_eq!(p.steps.len(), 4);
    assert!(matches!(
        p.steps[0],
        PortraitStep::Page {
            portrait: "BADELINE left normal",
            ..
        }
    ));
    assert!(matches!(
        p.steps[1],
        PortraitStep::Page {
            portrait: "BADELINE left normal",
            ..
        }
    ));
    assert!(matches!(p.steps[2], PortraitStep::Cue { id: 0, .. }));
    assert!(matches!(
        p.steps[3],
        PortraitStep::Page {
            portrait: "MADELINE right sad",
            ..
        }
    ));
}

#[test]
fn formatted_continuation_can_start_a_new_page() {
    let doc = b"INTRO=\n [OSHIRO right worried]\n {~}First.{/~}\n {~}Second.{/~}\n";
    let plan = plan_portrait_dialogue(doc, "INTRO").unwrap();
    assert_eq!(plan.steps.len(), 2);
    for step in &plan.steps {
        let PortraitStep::Page { portrait, tokens } = step else {
            panic!("expected an authored portrait page")
        };
        assert_eq!(*portrait, "OSHIRO right worried");
        assert!(compile_reveal_page(doc, tokens).is_ok());
    }
}

#[test]
fn silent_tail_cue_is_opt_in_and_does_not_consume_spoken_text() {
    use strawberry_parity::dialogue::plan_portrait_dialogue_with_silent_cues;
    let doc = b"A=[Ada] Hello{silent_trigger 3 light}\n[Bo] There.";
    assert!(plan_portrait_dialogue(doc, "A").is_err());
    let scene = plan_portrait_dialogue_with_silent_cues(doc, "A").unwrap();
    assert_eq!(
        scene.steps,
        [
            PortraitStep::Page {
                portrait: "Ada",
                tokens: vec![DialogueToken::Text("Hello")],
            },
            PortraitStep::Cue {
                id: 3,
                silent: true
            },
            PortraitStep::Page {
                portrait: "Bo",
                tokens: vec![DialogueToken::Text("There.")],
            },
        ]
    );
    for doc in [
        b"A=[Ada] Hello{trigger 3 light}\n[Bo] There.".as_slice(),
        b"A=[Ada] Hello{silent_trigger 3 light} There.",
    ] {
        assert!(plan_portrait_dialogue_with_silent_cues(doc, "A").is_err());
    }
}

#[test]
fn thoughts_apply_local_reveal_format_without_inserting_speech() {
    use strawberry_parity::dialogue::RevealPart;
    let doc = b"A=[Ada] {+thought}{!}Hmm{/!}{+endthought} Okay.\nTHOUGHT={# 696a6a}{~}\nENDTHOUGHT={/~}{#}";
    let plan = plan_portrait_dialogue(doc, "A").unwrap();
    let PortraitStep::Page { tokens, .. } = &plan.steps[0] else {
        panic!("expected page");
    };
    let parts = compile_reveal_page(doc, tokens).unwrap();
    assert!(parts.iter().any(|part| matches!(
        part,
        RevealPart::Glyph {
            character: 'H',
            color: Some([105, 106, 106]),
            wave: true,
            ..
        }
    )));
    assert!(parts.iter().any(|part| matches!(
        part,
        RevealPart::Glyph {
            character: 'O',
            color: None,
            wave: false,
            ..
        }
    )));
}
