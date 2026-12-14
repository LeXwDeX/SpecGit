//! The only YAML parsing and writing policy; every call site goes through it.
//! This module performs no file access, process execution or forge operations.
//! Limits are explicit so a dependency default change cannot loosen them silently.
use serde::{Serialize, de::DeserializeOwned};

/// Input cap shared with the declaration size limit. The library's reader
/// budget does not apply to in-memory input, so the entry points check it.
pub(crate) const MAX_BYTES: usize = 1024 * 1024;
const MAX_REPLAYED_EVENTS: usize = 100_000;

fn too_large() -> serde_saphyr::Error {
    <serde_saphyr::Error as serde::de::Error>::custom("YAML input exceeds 1 MiB")
}

fn options() -> serde_saphyr::Options {
    let mut o = serde_saphyr::Options::default();
    o.duplicate_keys = serde_saphyr::options::DuplicateKeyPolicy::Error;
    // `yes`/`no`/`on`/`off` are plain text, never booleans.
    o.strict_booleans = true;
    // Typed deserialization never sees `<<` as a merge, matching the previous parser.
    o.merge_keys = serde_saphyr::options::MergeKeyPolicy::AsOrdinary;
    // `~`, `null` and empty values stay readable as text for String fields, as before.
    o.null_as_string = true;
    o.emit_comments = false;
    o.with_snippet = false;
    // `.inf`, `.nan` and overflowing literals such as `1e9999` in skipped or
    // untyped values are read as text instead of failing the whole file.
    o.non_finite_float_policy = serde_saphyr::options::NonFiniteFloatPolicy::AsString;
    // Alias cost is bounded by total replay. Counts that only grow with input
    // size sit above what 1 MiB plus that replay can produce, so the input cap
    // and replay limits bind before they reject a large ordinary CI file.
    // Recorded anchor events stay fixed: nested anchors copy each event once
    // per open anchor, so that count bounds anchor memory.
    o.alias_limits.max_total_replayed_events = MAX_REPLAYED_EVENTS;
    o.alias_limits.max_replay_stack_depth = 16;
    o.alias_limits.max_alias_expansions_per_anchor = MAX_REPLAYED_EVENTS;
    let mut b = serde_saphyr::Budget::default();
    b.max_reader_input_bytes = Some(MAX_BYTES);
    b.max_events = 2 * MAX_BYTES;
    b.max_nodes = 2 * MAX_BYTES;
    b.max_aliases = MAX_REPLAYED_EVENTS;
    b.max_anchors = MAX_BYTES;
    b.max_recorded_anchor_events = 100_000;
    b.max_recorded_anchor_bytes = 4 * MAX_BYTES;
    b.max_depth = 32;
    b.flow_nesting_limit = 32;
    b.max_documents = 1;
    b.max_total_scalar_bytes = 4 * MAX_BYTES;
    b.max_merge_keys = 1_000;
    // The library default rejects 100+ aliases to fewer than a tenth as many
    // anchors, which ordinary CI files that reuse one `&defaults` hit.
    b.enforce_alias_anchor_ratio = false;
    o.budget = Some(b);
    o
}

pub(crate) fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, serde_saphyr::Error> {
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    serde_saphyr::from_slice_with_options(bytes, options())
}

pub(crate) fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, serde_saphyr::Error> {
    if text.len() > MAX_BYTES {
        return Err(too_large());
    }
    serde_saphyr::from_str_with_options(text, options())
}

/// Output style is pinned so a dependency default change cannot alter the
/// bytes written for an unchanged declaration.
fn serializer_options() -> serde_saphyr::SerializerOptions {
    let mut o = serde_saphyr::SerializerOptions::default();
    o.indent_step = 2;
    o.compact_list_indent = true;
    o.anchor_generator = None;
    o.min_fold_chars = 32;
    o.folded_wrap_chars = 80;
    o.tagged_enums = false;
    o.prefer_block_scalars = true;
    o.quote_all = false;
    // YAML 1.1 spellings such as `off` and `yes` stay quoted for other readers.
    o.yaml_12 = false;
    o.no_lang_directive = false;
    o
}

pub(crate) fn to_string<T: Serialize>(value: &T) -> Result<String, serde_saphyr::ser::Error> {
    serde_saphyr::to_string_with_options(value, serializer_options())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde::de::IgnoredAny;
    use serde_json::{Value, json};

    fn parse(text: &str) -> Result<Value, serde_saphyr::Error> {
        from_str(text)
    }

    #[test]
    fn duplicate_keys_are_rejected_at_every_level_including_skipped_values() {
        for text in [
            "a: 1\na: 2\n",
            "outer:\n  a: 1\n  a: 2\n",
            "outer: {a: 1, a: 2}\n",
            "list:\n  - a: 1\n    a: 2\n",
            "{a: 1, b: {c: 1, c: 2}}\n",
        ] {
            assert!(parse(text).is_err(), "accepted {text:?}");
            // CI files are read through IgnoredAny; the duplicate is still fatal.
            assert!(from_str::<IgnoredAny>(text).is_err(), "ignored {text:?}");
        }
        assert!(parse("a: 1\nb: 2\n").is_ok());
    }

    #[test]
    fn yes_no_on_off_are_text_and_never_booleans() {
        for word in ["yes", "no", "on", "off", "Yes", "NO", "On", "OFF", "y", "n"] {
            assert!(from_str::<bool>(word).is_err(), "{word} read as bool");
            assert_eq!(from_str::<String>(word).unwrap(), word);
            assert_eq!(parse(word).unwrap(), Value::String(word.into()));
        }
        assert!(from_str::<bool>("true").unwrap());
        assert!(!from_str::<bool>("false").unwrap());
    }

    #[test]
    fn null_spellings_stay_readable_as_text_for_string_fields() {
        #[derive(Deserialize)]
        struct Row {
            k: String,
        }
        for (text, expected) in [
            ("k: ~", "~"),
            ("k: null", "null"),
            ("k: Null", "Null"),
            ("k:", ""),
        ] {
            assert_eq!(from_str::<Row>(text).unwrap().k, expected, "{text:?}");
        }
        #[derive(Deserialize)]
        struct Optional {
            k: Option<String>,
        }
        assert_eq!(from_str::<Optional>("k: ~").unwrap().k, None);
        assert_eq!(
            from_str::<Vec<String>>("[~, null, a]").unwrap(),
            ["~", "null", "a"]
        );
    }

    #[test]
    fn merge_keys_are_ordinary_keys_and_tags_in_skipped_values_are_accepted() {
        let value = parse("base: &b {k: 1}\nuse:\n  <<: *b\n  own: 2\n").unwrap();
        assert_eq!(value["use"], json!({"<<": {"k": 1}, "own": 2}));
        // GitLab's `!reference` tag appears in values that SpecGit skips.
        assert!(
            from_str::<IgnoredAny>("a:\n  script:\n    - !reference [.setup, script]\n").is_ok()
        );
    }

    #[test]
    fn untyped_values_reject_sequence_and_mapping_keys_and_read_scalar_keys_as_text() {
        // serde_json objects only have text keys, so complex keys cannot be represented.
        for text in ["? [a]\n: x\n", "? {a: b}\n: x\n"] {
            assert!(parse(text).is_err(), "accepted {text:?}");
        }
        assert_eq!(
            parse("~: x\n1: y\ntrue: z\n").unwrap(),
            json!({"~": "x", "1": "y", "true": "z"})
        );
    }

    fn alias_tower(levels: usize, fan: usize) -> String {
        let leaf = vec!["x"; fan].join(",");
        let mut text = format!("a0: &a0 [{leaf}]\n");
        for level in 1..levels {
            let refs = vec![format!("*a{}", level - 1); fan].join(",");
            text.push_str(&format!("a{level}: &a{level} [{refs}]\n"));
        }
        text
    }

    #[test]
    fn exponential_alias_expansion_is_rejected_while_small_sharing_is_allowed() {
        assert!(parse(&alias_tower(3, 3)).is_ok());
        // 10^10 expanded nodes if the parser followed every alias.
        assert!(parse(&alias_tower(10, 10)).is_err());
        assert!(from_str::<IgnoredAny>(&alias_tower(10, 10)).is_err());
    }

    #[test]
    fn quadratic_alias_replay_of_one_large_anchor_is_rejected() {
        let make = |items: usize, refs: usize| {
            format!(
                "base: &b [{}]\nuse: [{}]\n",
                vec!["x"; items].join(","),
                vec!["*b"; refs].join(",")
            )
        };
        assert!(parse(&make(10, 3)).is_ok());
        // 900 * 1000 replayed events, far over the replay budget.
        let err = parse(&make(1000, 900)).unwrap_err().to_string();
        assert!(err.contains("replay"), "{err}");
    }

    #[test]
    fn many_jobs_reusing_one_small_anchor_are_accepted() {
        // More than 1,000 aliases to one anchor, all cheap to replay.
        let mut text = String::from(".defaults: &defaults\n  image: rust\n  tags: [docker]\n");
        for i in 0..1500 {
            text.push_str(&format!(
                "job{i}:\n  <<: *defaults\n  script: [make t{i}]\n"
            ));
        }
        assert!(parse(&text).is_ok());
        assert!(from_str::<IgnoredAny>(&text).is_ok());
    }

    #[test]
    fn more_than_a_thousand_hidden_templates_are_accepted() {
        let mut text = String::new();
        for i in 0..1200 {
            text.push_str(&format!(
                ".t{i}: &t{i}\n  image: rust\njob{i}:\n  <<: *t{i}\n  script: [make]\n"
            ));
        }
        assert!(parse(&text).is_ok());
        assert!(from_str::<IgnoredAny>(&text).is_ok());
    }

    #[test]
    fn non_finite_floats_in_skipped_and_untyped_values_are_accepted() {
        #[derive(Deserialize)]
        struct VersionOnly {
            version: u8,
        }
        for value in [".inf", "-.inf", ".nan", "1e9999"] {
            let text = format!("version: 2\nother: {{color: {value}}}\n");
            assert_eq!(
                from_str::<VersionOnly>(&text).unwrap().version,
                2,
                "{value}"
            );
            assert!(from_str::<IgnoredAny>(&text).is_ok(), "{value}");
            assert!(
                parse(&text).unwrap()["other"]["color"].is_string(),
                "{value}"
            );
        }
        assert_eq!(from_str::<String>("1e9999").unwrap(), "1e9999");
    }

    #[test]
    fn large_ci_files_without_aliases_are_accepted_up_to_the_input_cap() {
        let mut jobs = String::new();
        for i in 0..13_000 {
            jobs.push_str(&format!(
                "job{i}:\n  stage: test\n  script:\n    - make t{i}\n  tags: [docker]\n"
            ));
        }
        let flat = format!("[{}]", vec!["a"; 520_000].join(","));
        for text in [jobs, flat] {
            assert!(text.len() > 800 * 1024 && text.len() <= MAX_BYTES);
            assert!(parse(&text).is_ok());
            assert!(from_str::<IgnoredAny>(&text).is_ok());
        }
    }

    #[test]
    fn very_deep_nesting_is_rejected_quickly_in_flow_and_block_style() {
        let flow = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse(&flow(8)).is_ok());
        assert!(parse(&flow(100_000)).is_err());
        let block = |depth: usize| {
            (0..depth)
                .map(|i| format!("{}k{i}:\n", " ".repeat(i)))
                .collect::<String>()
        };
        assert!(parse(&block(8)).is_ok());
        // Kept under the input cap so the depth limit, not the cap, rejects it.
        let deep = block(200);
        assert!(deep.len() < MAX_BYTES);
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn oversized_scalars_and_extra_documents_are_rejected() {
        assert!(parse(&format!("k: {}\n", "a".repeat(1024))).is_ok());
        // A scalar replayed through aliases can exceed the 4 MiB scalar budget
        // from input that is itself under the cap.
        let replay = |refs: usize| {
            format!(
                "a: &a {}\nb: [{}]\n",
                "a".repeat(900 * 1024),
                vec!["*a"; refs].join(",")
            )
        };
        assert!(parse(&replay(3)).is_ok());
        let over = replay(5);
        assert!(over.len() < MAX_BYTES);
        assert!(parse(&over).is_err());
        assert!(parse("a: 1\n---\nb: 2\n").is_err());
    }

    #[test]
    fn in_memory_input_over_the_cap_is_rejected_even_without_large_scalars() {
        // Comments produce no events or scalars, so only the input cap catches this.
        let line = "# padding padding padding padding padding padding\n";
        let fits = format!("a: 1\n{}", line.repeat((MAX_BYTES - 16) / line.len()));
        assert!(fits.len() <= MAX_BYTES);
        assert!(parse(&fits).is_ok());
        let over = format!("a: 1\n{}", line.repeat(MAX_BYTES / line.len() + 1));
        assert!(over.len() > MAX_BYTES);
        assert!(
            parse(&over)
                .unwrap_err()
                .to_string()
                .contains("exceeds 1 MiB")
        );
        assert!(from_slice::<Value>(over.as_bytes()).is_err());
        let big_scalar = format!("k: {}\n", "a".repeat(5 * 1024 * 1024));
        assert!(
            parse(&big_scalar)
                .unwrap_err()
                .to_string()
                .contains("exceeds 1 MiB")
        );
    }

    #[test]
    fn serialized_text_that_could_be_another_type_is_quoted_and_round_trips() {
        #[derive(Debug, PartialEq, Deserialize, serde::Serialize)]
        struct Row {
            value: String,
        }
        for value in [
            "off",
            "yes",
            "No",
            "null",
            "~",
            "123",
            "1.5",
            "0x1F",
            "true",
            "a: b",
            "- a",
            "# c",
            "line1\nline2\n",
            "  padded  ",
            "",
            "it's",
            "say \"hi\"",
            "日本語",
            "\ttab",
        ] {
            let row = Row {
                value: value.into(),
            };
            let text = to_string(&row).unwrap();
            assert_eq!(
                from_str::<Row>(&text).unwrap(),
                row,
                "{value:?} via {text:?}"
            );
            // Same input, same bytes: a later rewrite must not introduce a diff.
            assert_eq!(to_string(&row).unwrap(), text);
        }
    }
}
