use super::*;

// Codex is only a registry key here; behavior tests supply synthetic rules.
fn rules_manifest(rules: &str) -> String {
    format!(
        r#"
id = "codex"

{rules}
"#
    )
}

fn screen(screen: &str) -> DetectionInput<'_> {
    DetectionInput {
        screen,
        osc_title: "",
        osc_progress: "",
    }
}

#[test]
fn rule_semantics_apply_gates_priority_and_line_regex() {
    let rules = Rules::read(
        Agent::Codex,
        &rules_manifest(
            r#"
[[rules]]
id = "low_contains"
state = "idle"
priority = 1
contains = ["match"]

[[rules]]
id = "high_nested_gates"
state = "working"
priority = 10
contains = ["match"]
all = [
  { any = [{ regex = ["w[io]n"] }, { contains = ["fallback"] }] },
]
not = [
  { contains = ["blocked"] },
]

[[rules]]
id = "line_regex"
state = "blocked"
priority = 20
line_regex = ["^exact line$"]
"#,
        ),
    )
    .unwrap();

    let high = rules.explain(screen("match win"));
    assert_eq!(high.detection.state, AgentState::Working);
    assert_eq!(
        high.matched_rule.as_ref().map(|rule| rule.id.as_str()),
        Some("high_nested_gates")
    );

    let not_gate = rules.explain(screen("match win blocked"));
    assert_eq!(not_gate.detection.state, AgentState::Idle);
    assert_eq!(
        not_gate.matched_rule.as_ref().map(|rule| rule.id.as_str()),
        Some("low_contains")
    );

    let line = rules.explain(screen("before\nexact line\nafter"));
    assert_eq!(line.detection.state, AgentState::Blocked);
    assert_eq!(
        line.matched_rule.as_ref().map(|rule| rule.id.as_str()),
        Some("line_regex")
    );
}

// A synthetic terminal protocol: live controls may precede a named divider
// and an optional panel, but a newer prompt/output makes them historical.
#[test]
fn end_anchored_footer_gates_allow_only_auxiliary_tail() {
    let rules = Rules::read(Agent::Codex, &rules_manifest(
        r#"
[[rules]]
id = "live_controls"
state = "blocked"
region = "whole_recent"
regex = ['(?i)(?:^|\n)controls:\s+(?:confirm-marker|select-marker\s+navigate-marker)\s+cancel-marker[ \t]*\n---[^\n]*(?:\npanel: \d+(?:\nrow: [^\n]+)+(?:\n… \+\d+ pending)?)?(?:\n[ \t]*)*\z']
"#,
    ))
    .unwrap();
    let footer = "controls: select-marker navigate-marker cancel-marker";
    for tail in [
        "--- name",
        "--- name\npanel: 5\nrow: active\nrow: pending\nrow: pending\nrow: pending\nrow: done\n",
        "--- name\npanel: 5\nrow: active\nrow: done\n… +3 pending",
    ] {
        let live = format!("old output\n{footer}\n{tail}");
        assert_eq!(
            rules.explain(screen(&live)).detection.state,
            AgentState::Blocked
        );
        for later in [
            "new output",
            "prompt:",
            "--- next\nprompt:",
            "prompt: continue…",
            "working: processing…",
            "…ordinary output",
            "finished…",
            "… +2 arbitrary words",
        ] {
            assert_eq!(
                rules
                    .explain(screen(&format!("{live}\n{later}")))
                    .detection
                    .state,
                AgentState::Idle
            );
        }
    }
    for tail in [
        "--- name\n… +2 pending",
        "--- name\nrow: active",
        "--- name\npanel: 5",
        "--- name\npanel: 5\nrow: active\n  working: processing…",
        "--- name\npanel: 5\nrow: active\n  prompt: continue…",
    ] {
        assert_eq!(
            rules
                .explain(screen(&format!("{footer}\n{tail}")))
                .detection
                .state,
            AgentState::Idle
        );
    }
    for controls in [
        "controls: confirm-marker cancel-marker",
        "controls: select-marker\nnavigate-marker cancel-marker",
        "controls:\nselect-marker\nnavigate-marker\ncancel-marker",
    ] {
        assert_eq!(
            rules
                .explain(screen(&format!("{controls}\n--- name")))
                .detection
                .state,
            AgentState::Blocked
        );
    }
    for controls in [
        "controls: select-marker cancel-marker",
        "controls: navigate-marker cancel-marker",
        "controls: confirm-marker",
        "controls: select-marker unrelated navigate-marker cancel-marker",
        "controls: select-marker\nprompt: navigate-marker cancel-marker",
    ] {
        assert_eq!(
            rules
                .explain(screen(&format!(
                    "confirm-marker navigate-marker\n{controls}\n--- name"
                )))
                .detection
                .state,
            AgentState::Idle
        );
    }
}

#[test]
fn paired_alternatives_require_complete_gates_at_bottom_buffer() {
    let rules = Rules::read(
        Agent::Codex,
        &rules_manifest(
            r#"
[[rules]]
id = "paired"
state = "blocked"
region = "bottom_non_empty_lines(3)"
visible_blocker = true
any = [
  { all = [
    { contains = ["alpha heading"] },
    { regex = ['alpha\s+control\s*\z'] },
  ] },
  { all = [
    { contains = ["beta heading"] },
    { regex = ['beta\s+control\s*\z'] },
  ] },
]
"#,
        ),
    )
    .unwrap();
    for text in [
        "alpha heading\nalpha control",
        "beta heading\nbeta\ncontrol",
    ] {
        let result = rules.explain(screen(text));
        assert_eq!(result.detection.state, AgentState::Blocked);
        assert!(result.detection.visible_blocker);
    }
    for text in [
        "alpha heading\nbeta control",
        "beta heading\nalpha control",
        "beta control",
        "beta heading",
        "beta heading\nbeta control\nnewer content",
        "beta heading\nfiller one\nfiller two\nbeta control",
    ] {
        let result = rules.explain(screen(text));
        assert!(result.matched_rule.is_none(), "{text}");
        assert!(!result.detection.visible_blocker, "{text}");
    }
}

#[test]
fn osc_regions_use_separate_inputs_and_share_rule_priority() {
    let rules = Rules::read(
        Agent::Codex,
        &rules_manifest(
            r#"
[[rules]]
id = "screen"
state = "idle"
priority = 10
region = "whole_recent"
visible_idle = true
contains = ["screen-marker"]

[[rules]]
id = "title"
state = "working"
priority = 20
region = "osc_title"
visible_working = true
regex = ['^title-marker$']

[[rules]]
id = "progress"
state = "blocked"
priority = 30
region = "osc_progress"
visible_blocker = true
regex = ['^progress-marker$']
"#,
        ),
    )
    .unwrap();
    for (screen, title, progress, state, rule) in [
        ("screen-marker", "", "", AgentState::Idle, "screen"),
        (
            "screen-marker",
            "title-marker",
            "",
            AgentState::Working,
            "title",
        ),
        (
            "screen-marker",
            "title-marker",
            "progress-marker",
            AgentState::Blocked,
            "progress",
        ),
        (
            "screen-marker title-marker progress-marker",
            "",
            "",
            AgentState::Idle,
            "screen",
        ),
    ] {
        let input = DetectionInput {
            screen,
            osc_title: title,
            osc_progress: progress,
        };
        let result = rules.explain(input);
        assert_eq!(result.detection.state, state);
        assert_eq!(
            result
                .matched_rule
                .as_ref()
                .map(|matched| matched.id.as_str()),
            Some(rule)
        );
        let detection = rules.detect(input);
        assert_eq!(detection.state, state);
        assert_eq!(detection.visible_idle, state == AgentState::Idle);
        assert_eq!(detection.visible_working, state == AgentState::Working);
        assert_eq!(detection.visible_blocker, state == AgentState::Blocked);
    }
    let swapped = rules.explain(DetectionInput {
        screen: "",
        osc_title: "progress-marker",
        osc_progress: "title-marker",
    });
    assert!(swapped.matched_rule.is_none());
}

#[test]
fn screen_regions_extract_structure_without_classifying_agent_state() {
    for (screen, spec, expected) in [
        ("old\n\nnew\n", "bottom_lines(2)", "\nnew\n"),
        (
            "before\n› input\nafter\n",
            "after_last_prompt_marker",
            "after\n",
        ),
        (
            "before\n› input\nafter\n",
            "before_current_prompt_marker",
            "before\n",
        ),
        (
            "before\n› input\nafter\n",
            "whole_recent_without_current_prompt_marker",
            "",
        ),
        (
            "no marker\n",
            "whole_recent_without_current_prompt_marker",
            "no marker\n",
        ),
        (
            "• old\n■ latest\n› input\n",
            "current_prompt_block_marker",
            "■ latest",
        ),
        (
            "• old\n■ latest\n› input\n",
            "after_current_prompt_block_marker",
            "■ latest\n› input\n",
        ),
        ("› old\n• new\n", "current_prompt_block_marker", ""),
        (
            "above\n\n───\nbody\n───\nfooter\n",
            "above_prompt_box",
            "above\n\n",
        ),
        (
            "above\n\n───\nbody\n───\nfooter\n",
            "last_non_empty_above_prompt_box",
            "above",
        ),
        (
            "above\n───\nbody\n───\nfooter\n",
            "prompt_box_body",
            "body\n",
        ),
        (
            "above\n───\nbody\n───\nfooter\n",
            "after_last_horizontal_rule",
            "footer\n",
        ),
    ] {
        assert_eq!(
            region(
                DetectionInput {
                    screen,
                    osc_title: "",
                    osc_progress: ""
                },
                spec
            ),
            expected,
            "region={spec}"
        );
    }
}

#[test]
fn every_agent_has_rules_unless_its_hook_tells_the_state() {
    for agent in Agent::ALL {
        let none = matches!(agent, Agent::Omp | Agent::Mastracode);
        assert_eq!(Rules::built_in(agent).is_none(), none, "{agent:?}");
    }
}

#[test]
fn manifest_validation_rejects_unknown_fields_empty_rules_invalid_regions_and_regexes() {
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "typo"
state = "working"
contain = ["Working"]
"#
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "empty"
state = "working"
"#
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "bad_region"
state = "working"
region = "after_last_promt_marker"
contains = ["Working"]
"#
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "bad_regex"
state = "working"
regex = ["["]
"#
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "bad_nested_regex"
state = "working"
any = [{ line_regex = ["["] }]
"#
        )
        .is_err()
    );
}

#[test]
fn manifest_validation_keeps_skip_rules_neutral() {
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "bad_skip_state"
state = "idle"
skip_state_update = true
contains = ["menu"]
"#
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            r#"
id = "codex"

[[rules]]
id = "bad_skip_visible"
state = "unknown"
skip_state_update = true
visible_blocker = true
contains = ["menu"]
"#
        )
        .is_err()
    );
}

#[test]
fn manifest_validation_rejects_excessive_rule_count() {
    let mut manifest = String::from(
        r#"
id = "codex"
"#,
    );
    for index in 0..129 {
        manifest.push_str(&format!(
            r#"
[[rules]]
id = "rule_{index}"
state = "idle"
contains = ["ready"]
"#
        ));
    }
    assert!(parse_manifest(&manifest).is_err());
}

#[test]
fn manifest_validation_rejects_excessive_gate_depth() {
    let manifest = r#"
id = "codex"

[[rules]]
id = "deep"
state = "idle"
contains = ["ready"]
all = [
  { contains = ["1"], all = [
    { contains = ["2"], all = [
      { contains = ["3"], all = [
        { contains = ["4"], all = [
          { contains = ["5"], all = [
            { contains = ["6"], all = [
              { contains = ["7"], all = [
                { contains = ["8"], all = [
                  { contains = ["9"] },
                ] },
              ] },
            ] },
          ] },
        ] },
      ] },
    ] },
  ] },
]
"#;
    assert!(parse_manifest(manifest).is_err());
}

#[test]
fn manifest_validation_rejects_excessive_matchers() {
    let matchers = (0..33)
        .map(|index| format!(r#""m{index}""#))
        .collect::<Vec<_>>()
        .join(", ");
    let manifest = format!(
        r#"
id = "codex"

[[rules]]
id = "many"
state = "idle"
contains = [{matchers}]
"#
    );
    assert!(parse_manifest(&manifest).is_err());
}

#[test]
fn bottom_non_empty_lines_uses_bottom_occurrence_for_repeated_text() {
    let content = "marker\nold\n\nmiddle\nmarker\nnew\n";
    assert_eq!(
        region(
            DetectionInput {
                screen: content,
                osc_title: "",
                osc_progress: ""
            },
            "bottom_non_empty_lines(2)"
        ),
        "marker\nnew\n"
    );
}

#[test]
fn top_non_empty_lines_uses_top_occurrence_for_repeated_text() {
    let content = "\nmarker\nold\n\nmiddle\nmarker\nnew\n";
    assert_eq!(
        region(
            DetectionInput {
                screen: content,
                osc_title: "",
                osc_progress: ""
            },
            "top_non_empty_lines(2)"
        ),
        "\nmarker\nold\n"
    );
}

#[test]
fn top_non_empty_lines_requires_a_canonical_positive_bounded_count() {
    let name = "top_non_empty_lines";
    assert!(validate_region_name(&format!("{name}(1)")).is_ok());
    assert!(validate_region_name(&format!("{name}({})", u16::MAX)).is_ok());
    for count in ["0", "01", "+1", "65536", "999999999999999999999999"] {
        assert!(
            validate_region_name(&format!("{name}({count})")).is_err(),
            "{name} accepted invalid count {count}"
        );
    }
}

#[test]
fn copilot_selection_blocker_pairs_footer_controls_and_rejects_unrelated_text() {
    let rules = Rules::built_in(Agent::GithubCopilot).unwrap();
    let detect = |text: &str| rules.detect(screen(text));

    for screen in [
        "↑↓ navigate · Enter to select · Esc to cancel",
        "Esc to cancel · Enter to confirm",
        "│ Enter to submit, Esc cancel │",
        "│ ↑↓ move · Enter accept │\n│ Esc to cancel │",
        "En\nter to sel\nect · Esc\nto cancel",
        "Esc to can\ncel · Ent\ner select",
    ] {
        let result = detect(screen);
        assert_eq!(
            result.state,
            AgentState::Blocked,
            "expected paired footer to block: {screen:?}"
        );
        assert!(
            result.visible_blocker,
            "expected visible_blocker for {screen:?}"
        );
    }

    for screen in [
        "Use Enter to select an option in the docs.\nSome unrelated explanation.\nPress Esc to cancel the operation.",
        "Enter to select\n\nEsc to cancel",
        "Press Enter to confirm the build",
        "Press Esc to cancel",
        "foo Enter to select bar Esc to cancel baz",
    ] {
        let result = detect(screen);
        assert_ne!(
            result.state,
            AgentState::Blocked,
            "unrelated prose or unpaired hints must not block: {screen:?}"
        );
    }
}

#[test]
fn copilot_background_agents_working_matches_within_fourteen_bottom_lines() {
    let rules = Rules::built_in(Agent::GithubCopilot).unwrap();
    let detect = |trailing_lines: usize| {
        let mut lines = vec!["◎ Waiting for background agents · 2 running".to_string()];
        for i in 1..=trailing_lines {
            lines.push(format!("footer line {i}"));
        }
        rules.detect(screen(&lines.join("\n")))
    };

    for trailing_lines in [0, 6, 10, 13] {
        let result = detect(trailing_lines);
        assert_eq!(
            result.state,
            AgentState::Working,
            "expected working with {trailing_lines} trailing non-empty lines"
        );
        assert!(result.visible_working);
    }

    let outside = detect(14);
    assert_ne!(
        outside.state,
        AgentState::Working,
        "line 15 from bottom must fall outside bottom_non_empty_lines(14)"
    );
}

#[test]
fn top_non_empty_lines_requires_engine_three_when_declared() {
    let manifest = r#"
id = "codex"
version = "1"
min_engine_version = 2

[[rules]]
id = "background"
state = "working"
region = " top_non_empty_lines(1) "
contains = ["active"]
"#;
    assert!(parse_manifest(manifest).is_err());
}

/// Detection takes a shorter way than `explain`, so both must agree on every screen.
#[test]
fn detection_agrees_with_explain_on_screens_made_of_rule_text() {
    fn needles(gate: &CompiledGate, found: &mut Vec<String>) {
        found.extend(gate.contains.iter().cloned());
        found.extend(gate.regex.iter().chain(&gate.line_regex).map(|regex| {
            // Close enough to the pattern to match many of them.
            let text: String = regex.as_str().replace("\\s+", " ");
            text.chars()
                .filter(|c| !"^$\\?*+()[]|".contains(*c))
                .collect()
        }));
        for nested in gate.all.iter().chain(&gate.any).chain(&gate.not_gate) {
            needles(nested, found);
        }
    }
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % limit as u64) as usize
    };
    let titles = ["", "\u{2810} Building", "\u{2733} Ready", "Claude"];
    let progress = ["", "4;3;", "4;0;"];
    let mut matched = 0;
    for agent in Agent::ALL {
        let Some(rules) = Rules::built_in(agent) else {
            continue;
        };
        let mut lines = vec![
            String::new(),
            "\u{276f} ".into(),
            "> ".into(),
            "\u{2500}".repeat(40),
            "plain text".into(),
        ];
        for rule in &rules.compiled {
            needles(&rule.gate, &mut lines);
        }
        for _ in 0..150 {
            let screen: String = (0..random(14))
                .map(|_| {
                    let line = &lines[random(lines.len())];
                    let line = if random(4) == 0 {
                        line.to_uppercase()
                    } else {
                        line.clone()
                    };
                    line + "\n"
                })
                .collect();
            let input = DetectionInput {
                screen: &screen,
                osc_title: titles[random(titles.len())],
                osc_progress: progress[random(progress.len())],
            };
            let explained = rules.explain(input);
            matched += usize::from(explained.matched_rule.is_some());
            assert_eq!(
                rules.detect(input),
                explained.detection,
                "{agent:?}: {input:?}"
            );
        }
    }
    assert!(matched > 500, "only {matched} screens matched a rule");
}
