use specgit::{
    config::{
        Declaration, INIT_CHECK_IDS, Labels, Language, Notification, Source, Template, Templates,
    },
    diagnostic::Code,
};
fn parse(text: &str) -> Result<Declaration, specgit::diagnostic::Diagnostic> {
    Declaration::parse(text.as_bytes())
}
#[test]
fn defaults_and_full_roundtrip_preserve_shared_choices() {
    let d = Declaration::parse(b"version: 2\n").unwrap();
    assert_eq!(d.language, Language::En);
    assert_eq!(d.validation.labels, Labels::Off);
    assert_eq!(d.observation.poll_seconds, 15);
    assert_eq!(d.observation.max_wait_seconds, 1800);
    assert_eq!(
        d.observation.notify,
        vec![Notification::Attention, Notification::Completed]
    );
    assert!(d.remote.is_none());
    assert!(!d.agent.native_auto_merge);
    assert!(!d.agent.close_issues_after_merge);
    assert!(d.init_policy.required_checks.is_empty());
    let full = br#"version: 2
remote: upstream
provider: gitlab
target: preview
language: zh
validation: {titles: true, labels: project, bodies: true}
init_policy: {required_checks: [target.protection]}
tags: [{name: 'area::cli', color: '336699', description: CLI}]
templates:
  issue: {source: inline, body: 'Why {{title}}', required_sections: [Why]}
  pr: {source: repository, path: .gitlab/merge_request_templates/release.md}
agent: {native_auto_merge: true, close_issues_after_merge: false}
observation: {poll_seconds: 30, max_wait_seconds: 900, notify: [completed]}
"#;
    let d = Declaration::parse(full).unwrap();
    let d2 = Declaration::parse(&d.bytes().unwrap()).unwrap();
    assert_eq!(d2.language, Language::Zh);
    assert_eq!(d2.target.as_deref(), Some("preview"));
    assert_eq!(d2.templates.issue.body, d.templates.issue.body);
    assert_eq!(d2.init_policy.required_checks, ["target.protection"]);
}
#[test]
fn rejects_unknown_duplicate_conflicting_and_unbounded_input() {
    for bad in [
        "version: 2\nversion: 2",
        "version: 2\ntoken: secret",
        "version: 3",
        "version: 2\nlanguage: fr",
        "version: 2\nvalidation: {titles: true, titles: false}",
        "version: 2\nvalidation: {extra: 1}",
        "version: 2\ninit_policy: {optional_checks: [target.protection]}",
        "version: 2\ninit_policy: {required_checks: [unknown.check]}",
        "version: 2\ninit_policy: {required_checks: [target.protection, target.protection]}",
        "version: 2\nobservation: {poll_seconds: 0}",
        "version: 2\nobservation: {poll_seconds: 3601}",
        "version: 2\nobservation: {max_wait_seconds: 999999}",
        "version: 2\nobservation: {max_wait_seconds: 86401}",
        "version: 2\nobservation: {poll_seconds: 30, max_wait_seconds: 29}",
        "version: 2\nobservation: {notify: [completed, completed]}",
        "version: 2\nverification: {required_checks: [test, test]}",
        "version: 2\nvalidation: {labels: project}",
        "version: 2\ntemplates: {issue: {source: builtin, body: text}}",
        "version: 2\ntemplates: {issue: {source: repository, path: ../user}}",
        "version: 2\ntemplates: {issue: {source: inline}}",
        "version: 2\ntarget: x.lock",
        "version: 2\ntarget: x/../y",
        "version: 2\nremote: --all",
        "version: 2\ntemplates: {pr: {source: repository, path: 'C:\\user'}}",
        "version: 2\ntemplates: {pr: {source: builtin, required_sections: []}}",
    ] {
        assert!(
            Declaration::parse(bad.as_bytes()).is_err(),
            "accepted {bad}"
        );
    }
    assert_eq!(
        Declaration::parse(b"version: 1\ndelivery: legacy\n")
            .unwrap_err()
            .code,
        Code::MigrationRequired
    );
    assert_eq!(
        Declaration::parse(&vec![b' '; 1024 * 1024 + 1])
            .unwrap_err()
            .code,
        Code::InputLimit
    );
}

#[test]
fn observation_configuration_accepts_documented_upper_bounds() {
    let declaration = Declaration::parse(
        b"version: 2\nobservation: {poll_seconds: 3600, max_wait_seconds: 86400, notify: []}\n",
    )
    .unwrap();
    assert_eq!(declaration.observation.poll_seconds, 3600);
    assert_eq!(declaration.observation.max_wait_seconds, 86400);
    assert!(declaration.observation.notify.is_empty());
}

#[test]
fn init_policy_schema_ids_match_runtime_validation() {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../schemas/declaration.schema.json")).unwrap();
    let ids = schema["properties"]["init_policy"]["properties"]["required_checks"]["items"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids, INIT_CHECK_IDS);
}
#[test]
fn off_is_a_string_enum_and_invalid_files_are_unchanged() {
    let d = Declaration::parse(b"version: 2\nvalidation: {labels: off}\n").unwrap();
    assert_eq!(d.validation.labels, Labels::Off);
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let original = b"version: 2\nunknown: secret";
    std::fs::write(root.join(".specgit.yaml"), original).unwrap();
    assert!(specgit::config::read(&root).is_err());
    assert_eq!(std::fs::read(root.join(".specgit.yaml")).unwrap(), original);
}

#[test]
fn retired_checks_require_an_actionable_migration_and_agent_preferences_are_strict() {
    let error =
        Declaration::parse(b"version: 2\nverification: {required_checks: [test]}\n").unwrap_err();
    assert_eq!(error.code, Code::MigrationRequired);
    assert!(error.remedy.contains("native forge"));
    for yaml in [
        "agent: {native_auto_merge: true, native_auto_merge: false}",
        "agent: {close_issues_after_merge: yes}",
        "agent: {merge: true}",
    ] {
        assert!(Declaration::parse(format!("version: 2\n{yaml}\n").as_bytes()).is_err());
    }
    let d = Declaration::parse(
        b"version: 2\nagent: {native_auto_merge: true, close_issues_after_merge: true}\n",
    )
    .unwrap();
    let roundtrip = Declaration::parse(&d.bytes().unwrap()).unwrap();
    assert!(roundtrip.agent.native_auto_merge && roundtrip.agent.close_issues_after_merge);
}

#[test]
fn duplicate_keys_are_rejected_in_block_flow_nested_and_list_mappings() {
    for bad in [
        "version: 2\nlanguage: en\nlanguage: zh\n",
        "version: 2\nagent:\n  native_auto_merge: true\n  native_auto_merge: false\n",
        "version: 2\nagent: {native_auto_merge: true, native_auto_merge: false}\n",
        "version: 2\ntags:\n  - name: a\n    color: '336699'\n    color: '336698'\n",
        "version: 2\ntemplates:\n  issue:\n    source: inline\n    body: x\n    body: y\n",
        "{version: 2, version: 2}\n",
    ] {
        assert!(parse(bad).is_err(), "accepted {bad:?}");
    }
}

#[test]
fn yes_no_on_off_are_not_booleans_but_remain_valid_text() {
    for word in ["yes", "no", "on", "off", "Yes", "NO", "On"] {
        for field in [
            "agent: {native_auto_merge: W}",
            "agent: {close_issues_after_merge: W}",
            "validation: {titles: W}",
            "validation: {bodies: W}",
        ] {
            let text = format!("version: 2\n{}\n", field.replace('W', word));
            assert!(parse(&text).is_err(), "accepted {text:?}");
        }
        // The same words are ordinary text in string fields.
        let d = parse(&format!("version: 2\nremote: {word}\n")).unwrap();
        assert_eq!(d.remote.as_deref(), Some(word));
    }
    let d =
        parse("version: 2\nagent: {native_auto_merge: true, close_issues_after_merge: false}\n")
            .unwrap();
    assert!(d.agent.native_auto_merge && !d.agent.close_issues_after_merge);
}

#[test]
fn null_spellings_follow_the_field_type_and_collections_reject_explicit_null() {
    // String fields keep the literal text, as the previous parser did.
    let d = parse("version: 2\ntags: [{name: a, color: '336699', description: ~}]\n").unwrap();
    assert_eq!(d.tags[0].description, "~");
    let d = parse("version: 2\ntags: [{name: a, color: '336699', description: null}]\n").unwrap();
    assert_eq!(d.tags[0].description, "null");
    let d = parse("version: 2\ntags: [{name: a, color: '336699', description: }]\n").unwrap();
    assert_eq!(d.tags[0].description, "");
    // Optional fields treat null spellings as absent.
    for value in ["~", "null", ""] {
        let d = parse(&format!("version: 2\nremote: {value}\ntarget: {value}\n")).unwrap();
        assert!(d.remote.is_none() && d.target.is_none(), "{value:?}");
    }
    // As with the previous parser, an explicit null does not stand in for an empty collection.
    for bad in [
        "version: 2\ntags: ~\n",
        "version: 2\nvalidation: ~\n",
        "version: 2\nagent: ~\n",
        "version: 2\nobservation: {notify: ~}\n",
        "version: 2\ntemplates: {issue: {source: inline, body: ~}}\n",
    ] {
        assert!(parse(bad).is_err(), "accepted {bad:?}");
    }
}

#[test]
fn explicit_type_tags_are_rejected_for_text_fields() {
    assert!(parse("version: 2\ntags: [{name: a, color: !!int 336699}]\n").is_err());
    assert!(parse("version: 2\nremote: !!int 7\n").is_err());
    // An unquoted all-digit scalar is still read as the text it spells.
    let d = parse("version: 2\ntags: [{name: a, color: 336699}]\n").unwrap();
    assert_eq!(d.tags[0].color, "336699");
}

#[test]
fn serialized_declarations_round_trip_values_that_need_quoting() {
    let inline = |body: String| Template {
        source: Source::Inline,
        body: Some(body),
        title: Some("yes".into()),
        required_sections: Some(vec!["off".into(), "null".into(), "123".into()]),
        ..Template::default()
    };
    let long_body = "word ".repeat(4000) + "tail\nsecond line\n";
    let mut declaration = Declaration {
        remote: Some("~".into()),
        target: Some("null".into()),
        language: Language::Zh,
        templates: Templates {
            issue: inline("line one\n\n  indented: colon\n# not a comment\n---\n".into()),
            pr: inline(long_body),
        },
        ..Declaration::default()
    };
    for (index, name) in ["on", "yes", "null", "123", "1e3", "true"]
        .into_iter()
        .enumerate()
    {
        declaration.tags.push(specgit::config::Tag {
            name: name.into(),
            // Digits only, and a spelling that a YAML float parser would accept.
            color: ["123456", "000000", "123e45", "000e00", "1e0000", "999999"][index].into(),
            description: ["off", "~", "null", "a: b", "- x", "'q' \"d\""][index].into(),
        });
    }
    let bytes = declaration.bytes().unwrap();
    let again = Declaration::parse(&bytes).unwrap();
    assert_eq!(again, declaration);
    // Re-serializing what was read is stable, so a later rewrite never shows a diff.
    assert_eq!(again.bytes().unwrap(), bytes);
}

#[test]
fn bytes_over_keeps_equivalent_files_and_rewrites_changed_ones() {
    // Library-era style: single quotes, flow maps, unquoted `off`, comments.
    let old = b"# note\nversion: 2\nlanguage: 'zh'\nvalidation: {labels: off}\ntags:\n- {name: a, color: '336699', description: 'off'}\n";
    let parsed = Declaration::parse(old).unwrap();
    assert_eq!(parsed.bytes_over(Some(old)).unwrap(), old);
    let mut changed = parsed.clone();
    changed.language = Language::En;
    let written = changed.bytes_over(Some(old)).unwrap();
    assert_ne!(written, old);
    assert_eq!(Declaration::parse(&written).unwrap(), changed);
    // Absent or unreadable preimages are replaced by the canonical form.
    assert_eq!(parsed.bytes_over(None).unwrap(), parsed.bytes().unwrap());
    assert_eq!(
        parsed.bytes_over(Some(b"version: 2\nbogus: 1\n")).unwrap(),
        parsed.bytes().unwrap()
    );
}
