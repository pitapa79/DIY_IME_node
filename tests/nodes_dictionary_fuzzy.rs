#![cfg(feature = "opt-in-nodes")]

#[path = "support/mod.rs"]
mod test_host;
use std::sync::Arc;

use crate::test_host::{
    Candidate, ChoiceOption, Packet,
    node::{CoreError, Inputs, Node, OutputValue, PrepareResources, RootConstraint, RunContext},
    opt_in::dictionary_fuzzy::{DictionaryFuzzy, FuzzyDictionary, KIND, MAX_LIMIT},
};
use serde_json::{Value, json};

const SAMPLE: &[u8] = include_bytes!("../examples/nodes/dictionary_fuzzy/dictionary.tsv");

fn text(value: &str) -> Packet {
    Packet::new(Candidate::Text {
        text: value.into(),
        meta: None,
    })
}
fn context() -> RunContext<'static> {
    RunContext {
        run_id: 1,
        plan_version: 1,
        node_id: "dictionary-fuzzy",
        input: None,
    }
}
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../examples/nodes/dictionary_fuzzy/contract.json"
    ))
    .unwrap()
}
struct MemoryResources(std::collections::BTreeMap<String, Arc<[u8]>>);
impl PrepareResources for MemoryResources {
    fn read(&mut self, reference: &str, maximum: usize) -> Result<Arc<[u8]>, CoreError> {
        assert_eq!(
            maximum,
            crate::test_host::nodes::dictionary_exact::MAX_FILE_BYTES
        );
        self.0
            .get(reference)
            .cloned()
            .ok_or_else(|| CoreError::new("resource-read", "test resource missing"))
    }
}
fn resources(bytes: &[u8]) -> MemoryResources {
    MemoryResources([("dictionary.tsv".into(), Arc::from(bytes))].into())
}
fn prepared(bytes: &[u8], config: &Value) -> Arc<dyn crate::test_host::node::PreparedNode> {
    DictionaryFuzzy
        .prepare(config, &mut resources(bytes))
        .unwrap()
        .unwrap()
}
fn expected_packet(case: &Value) -> Packet {
    let options = case["expected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| ChoiceOption {
            value: Candidate::Text {
                text: option["text"].as_str().unwrap().into(),
                meta: None,
            },
            score: Some(option["score"].as_f64().unwrap()),
        })
        .collect();
    Packet::new(Candidate::Choice { options })
}
#[test]
fn fixture_cases_match_the_prepared_node() {
    let fixture = fixture();
    assert_eq!(fixture["kind"], KIND);
    for case in fixture["cases"].as_array().unwrap() {
        let config = case.get("config").unwrap_or(&fixture["defaultConfig"]);
        let node = prepared(SAMPLE, config);
        let input: Inputs = [(
            "in".into(),
            OutputValue::Data(Arc::new(text(case["input"].as_str().unwrap()))),
        )]
        .into();
        let before = input.clone();
        let outputs = node.execute(context(), &input).unwrap();
        assert_eq!(
            outputs["out"],
            OutputValue::Data(Arc::new(expected_packet(case))),
            "case={}",
            case["id"]
        );
        assert_eq!(input, before, "input must not change: case={}", case["id"]);
        // The prepared dictionary is immutable: a second run agrees exactly.
        let again = node.execute(context(), &input).unwrap();
        assert_eq!(again["out"], outputs["out"], "case={}", case["id"]);
    }
}
#[test]
fn prepared_node_distinguishes_no_output_missing_and_invalid_inputs() {
    let fixture = fixture();
    let node = prepared(SAMPLE, &fixture["defaultConfig"]);
    let no_output: Inputs = [("in".into(), OutputValue::NoOutput)].into();
    assert_eq!(
        node.execute(context(), &no_output).unwrap()["out"],
        OutputValue::NoOutput
    );
    assert_eq!(
        node.execute(context(), &Inputs::new()).unwrap_err().code,
        "missing-input"
    );
    let too_long: Inputs = [(
        "in".into(),
        OutputValue::Data(Arc::new(text(&"a".repeat(4097)))),
    )]
    .into();
    assert_eq!(
        node.execute(context(), &too_long).unwrap_err().code,
        "dictionary-input-limit"
    );
    let wrong_root: Inputs = [(
        "in".into(),
        OutputValue::Data(Arc::new(Packet::new(Candidate::Sequence { items: vec![] }))),
    )]
    .into();
    assert_eq!(
        node.execute(context(), &wrong_root).unwrap_err().code,
        "invalid-root"
    );
    let bad_packet: Inputs = [(
        "in".into(),
        OutputValue::Data(Arc::new(Packet {
            version: 99,
            root: Candidate::Text {
                text: "a".into(),
                meta: None,
            },
        })),
    )]
    .into();
    assert_eq!(
        node.execute(context(), &bad_packet).unwrap_err().code,
        "invalid-packet"
    );
}
#[test]
fn definition_and_config_rules_match_the_contract() {
    let node = DictionaryFuzzy;
    let definition = node.definition();
    assert_eq!(definition.kind, KIND);
    assert_eq!(definition.version, 1);
    assert_eq!(definition.inputs[0].port.root, RootConstraint::Text);
    assert_eq!(definition.inputs[0].port.language.as_deref(), Some("ja"));
    assert_eq!(definition.outputs[0].root, RootConstraint::Choice);
    assert_eq!(
        definition.default_config,
        json!({ "path": "dictionary.tsv", "limit": 64, "maxDistance": 1 })
    );
    for invalid in fixture()["invalidConfigs"].as_array().unwrap() {
        assert_eq!(
            node.validate_config(invalid).unwrap_err().code,
            "invalid-config",
            "{invalid}"
        );
    }
    for invalid in [
        Value::Null,
        json!([]),
        json!({ "path": "dictionary.tsv", "limit": 1.5 }),
        json!({ "path": "dictionary.tsv", "limit": true }),
        json!({ "path": "a\0b", "limit": 64 }),
    ] {
        assert_eq!(
            node.validate_config(&invalid).unwrap_err().code,
            "invalid-config",
            "{invalid}"
        );
    }
    assert_eq!(
        node.execute(context(), &Inputs::new(), &definition.default_config)
            .unwrap_err()
            .code,
        "dictionary-not-prepared"
    );
}
#[test]
fn prepare_failures_keep_dictionary_exact_error_codes() {
    let fixture = fixture();
    let config = &fixture["defaultConfig"];
    // Missing resource: resource-read maps to dictionary-read.
    let mut empty = MemoryResources(Default::default());
    assert_eq!(
        DictionaryFuzzy
            .prepare(config, &mut empty)
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-read"
    );
    // Duplicate reading/surface pair is a format error at prepare time.
    let duplicate = "reading\tsurface\tweight\nあ\t亜\t1\nあ\t亜\t2\n";
    assert_eq!(
        DictionaryFuzzy
            .prepare(config, &mut resources(duplicate.as_bytes()))
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-format"
    );
    // A broken header never produces a prepared node.
    let broken = "reading\tsurface\nあ\t亜\t1\n";
    assert_eq!(
        DictionaryFuzzy
            .prepare(config, &mut resources(broken.as_bytes()))
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-format"
    );
}
#[test]
fn pure_lookup_rejects_limits_outside_node_contract() {
    let dictionary = FuzzyDictionary::from_tsv_bytes(SAMPLE).unwrap();
    for limit in [0, MAX_LIMIT + 1] {
        assert_eq!(
            dictionary
                .lookup_packet(&text("か"), limit, 1)
                .unwrap_err()
                .code,
            "invalid-config"
        );
    }
}

#[test]
fn pure_api_agrees_with_the_prepared_node() {
    let dictionary = FuzzyDictionary::from_tsv_bytes(SAMPLE).unwrap();
    let packet = dictionary.lookup_packet(&text("ほんき"), 64, 1).unwrap();
    let fixture = fixture();
    let case = &fixture["cases"][0];
    assert_eq!(packet, expected_packet(case));
    assert_eq!(
        dictionary
            .lookup_output(&OutputValue::NoOutput, 64, 1)
            .unwrap(),
        OutputValue::NoOutput
    );
}

/// 小さな文字集合の辞書で、全読みとの完全な編集距離表から作った期待順序と一致する。
#[test]
fn indexed_lookup_matches_a_full_scan_reference() {
    fn distance(a: &[char], b: &[char]) -> usize {
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, x) in a.iter().enumerate() {
            let mut diagonal = row[0];
            row[0] = i + 1;
            for (j, y) in b.iter().enumerate() {
                let above = row[j + 1];
                row[j + 1] = (above + 1)
                    .min(row[j] + 1)
                    .min(diagonal + usize::from(x != y));
                diagonal = above;
            }
        }
        row[b.len()]
    }
    let alphabet = ['あ', 'い', 'う', 'か', 'き', 'ア', 'a', '漢'];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize % bound
    };
    let mut tsv = String::from("reading\tsurface\tweight\n");
    let mut rows: std::collections::BTreeMap<String, Vec<(String, f64)>> = Default::default();
    for line in 0..600 {
        let reading: String = (0..1 + next(5))
            .map(|_| alphabet[next(alphabet.len())])
            .collect();
        let surface = format!("候補{line}");
        tsv.push_str(&format!("{reading}\t{surface}\t{line}\n"));
        rows.entry(reading)
            .or_default()
            .push((surface, line as f64));
    }
    let dictionary = FuzzyDictionary::from_tsv_bytes(tsv.as_bytes()).unwrap();
    for query in 0..300 {
        let input: String = (0..1 + next(6))
            .map(|_| alphabet[next(alphabet.len())])
            .collect();
        let chars: Vec<char> = input.chars().collect();
        for max_distance in 0..=3 {
            let mut expected: Vec<(usize, &String, &(String, f64))> = rows
                .iter()
                .filter_map(|(reading, entries)| {
                    let d = distance(&chars, &reading.chars().collect::<Vec<_>>());
                    (d <= max_distance).then_some((d, reading, entries))
                })
                .flat_map(|(d, reading, entries)| entries.iter().map(move |e| (d, reading, e)))
                .collect();
            expected.sort_by_key(|(d, ..)| *d);
            let limit = [1, 7, 64, MAX_LIMIT][query % 4];
            let expected: Vec<ChoiceOption> = expected
                .into_iter()
                .take(limit)
                .map(|(_, _, (surface, score))| ChoiceOption {
                    value: Candidate::Text {
                        text: surface.clone(),
                        meta: None,
                    },
                    score: Some(*score),
                })
                .collect();
            let expected = Packet::new(Candidate::Choice { options: expected });
            // 組み立てた直後の1回目（全件走査）と、2回目以降（索引）の両方を確かめる。
            let fresh = FuzzyDictionary::from_tsv_bytes(tsv.as_bytes()).unwrap();
            assert_eq!(
                fresh
                    .lookup_packet(&text(&input), limit, max_distance)
                    .unwrap(),
                expected,
                "first lookup: input {input} maxDistance {max_distance} limit {limit}"
            );
            assert_eq!(
                dictionary
                    .lookup_packet(&text(&input), limit, max_distance)
                    .unwrap(),
                expected,
                "input {input} maxDistance {max_distance} limit {limit}"
            );
        }
    }
}
