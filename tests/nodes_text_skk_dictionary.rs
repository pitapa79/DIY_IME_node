#![cfg(feature = "opt-in-nodes")]

#[path = "support/mod.rs"]
mod test_host;
use std::sync::Arc;

use crate::test_host::{
    Candidate, ChoiceOption, Packet,
    node::{CoreError, Inputs, Node, OutputValue, PrepareResources, PreparedNode, RunContext},
    opt_in::text_skk_dictionary::{KIND, TextSkkDictionary},
};
use serde_json::Value;

const SAMPLE: &[u8] = include_bytes!("../examples/nodes/text_skk_dictionary/dictionary.skk");

fn context() -> RunContext<'static> {
    RunContext {
        run_id: 1,
        plan_version: 1,
        node_id: "test",
        input: None,
    }
}
fn text(value: &str) -> Packet {
    Packet::new(Candidate::Text {
        text: value.into(),
        meta: None,
    })
}
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../examples/nodes/text_skk_dictionary/contract.json"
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
    MemoryResources([("dictionary.skk".into(), Arc::from(bytes))].into())
}
fn prepared(bytes: &[u8], config: &Value) -> Arc<dyn PreparedNode> {
    TextSkkDictionary
        .prepare(config, &mut resources(bytes))
        .unwrap()
        .unwrap()
}
fn expected_packet(case: &Value) -> Packet {
    let options = case["expected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| ChoiceOption {
            value: Candidate::Text {
                text: item.as_str().unwrap().into(),
                meta: None,
            },
            score: None,
        })
        .collect();
    Packet::new(Candidate::Choice { options })
}
#[test]
fn fixture_cases_match_the_prepared_node() {
    let fixture = fixture();
    assert_eq!(fixture["kind"], KIND);
    for case in fixture["cases"].as_array().unwrap() {
        let node = prepared(SAMPLE, &fixture["defaultConfig"]);
        let input: Inputs = [(
            "in".into(),
            OutputValue::Data(Arc::new(text(case["input"].as_str().unwrap()))),
        )]
        .into();
        let outputs = node.execute(context(), &input).unwrap();
        assert_eq!(
            outputs["out"],
            OutputValue::Data(Arc::new(expected_packet(case))),
            "case={case}"
        );
        let again = node.execute(context(), &input).unwrap();
        assert_eq!(again["out"], outputs["out"], "case={case}");
    }
}
#[test]
fn prepared_node_distinguishes_no_output_missing_and_invalid_inputs() {
    let node = prepared(SAMPLE, &fixture()["defaultConfig"]);
    let no_output: Inputs = [("in".into(), OutputValue::NoOutput)].into();
    assert_eq!(
        node.execute(context(), &no_output).unwrap()["out"],
        OutputValue::NoOutput
    );
    let missing: Inputs = [].into();
    assert_eq!(
        node.execute(context(), &missing).unwrap_err().code,
        "missing-input"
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
}
#[test]
fn plain_execute_reports_not_prepared_and_configs_are_strict() {
    let config = fixture()["defaultConfig"].clone();
    let inputs: Inputs = [("in".into(), OutputValue::Data(Arc::new(text("かんじ"))))].into();
    assert_eq!(
        TextSkkDictionary
            .execute(context(), &inputs, &config)
            .unwrap_err()
            .code,
        "dictionary-not-prepared"
    );
    for invalid in fixture()["invalidConfigs"].as_array().unwrap() {
        assert_eq!(
            TextSkkDictionary.validate_config(invalid).unwrap_err().code,
            "invalid-config",
            "{invalid}"
        );
    }
}
#[test]
fn prepare_failures_keep_their_error_codes() {
    let config = fixture()["defaultConfig"].clone();
    let mut empty = MemoryResources(Default::default());
    assert_eq!(
        TextSkkDictionary
            .prepare(&config, &mut empty)
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-read"
    );
    assert_eq!(
        TextSkkDictionary
            .prepare(&config, &mut resources(b"bad line without slashes\n"))
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-format"
    );
    assert_eq!(
        TextSkkDictionary
            .prepare(&config, &mut resources("x /a".as_bytes()))
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-format"
    );
    assert_eq!(
        TextSkkDictionary
            .prepare(&config, &mut resources(&[0xFF, 0xFE, 0x61]))
            .err()
            .expect("prepare must fail")
            .code,
        "dictionary-read"
    );
}

#[test]
fn parser_rejects_oversized_dictionaries() {
    use crate::test_host::{
        nodes::dictionary_exact::MAX_FILE_BYTES, opt_in::text_skk_dictionary::SkkDictionary,
    };
    let bytes = vec![b';'; MAX_FILE_BYTES + 1];
    assert_eq!(
        SkkDictionary::from_skk_bytes(&bytes).unwrap_err().code,
        "dictionary-limit"
    );
}

/// 同じ見出し語が複数行に分かれた辞書で、ファイル順に候補を集めた期待結果と一致する。
/// 組み立て直後の1回目の検索と、地図を使う2回目以降の検索の両方を確かめる。
#[test]
fn indexed_lookup_matches_a_file_order_reference() {
    use crate::test_host::opt_in::text_skk_dictionary::SkkDictionary;
    let headings = ["あ", "い", "あい", "かn", "漢", "a"];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize % bound
    };
    let mut skk = String::from(";; okuri-nasi entries.\n");
    let mut rows: Vec<(&str, String)> = Vec::new();
    for line in 0..200 {
        let heading = headings[next(headings.len())];
        let count = 1 + next(4);
        let parts: Vec<String> = (0..count)
            .map(|part| {
                if next(3) == 0 {
                    format!("候補{line}-{part};注釈")
                } else {
                    format!("候補{line}-{part}")
                }
            })
            .collect();
        for part in &parts {
            rows.push((heading, part.split(';').next().unwrap().to_owned()));
        }
        skk.push_str(&format!("{heading} /{}/\n", parts.join("/")));
        if next(10) == 0 {
            skk.push_str("; comment\n\n");
        }
    }
    let dictionary = SkkDictionary::from_skk_bytes(skk.as_bytes()).unwrap();
    for query in 0..200 {
        let input = headings[next(headings.len())];
        let limit = [1, 3, 64, 1024][query % 4];
        let expected = Packet::new(Candidate::Choice {
            options: rows
                .iter()
                .filter(|row| row.0 == input)
                .take(limit)
                .map(|(_, candidate)| ChoiceOption {
                    value: Candidate::Text {
                        text: candidate.clone(),
                        meta: None,
                    },
                    score: None,
                })
                .collect(),
        });
        let fresh = SkkDictionary::from_skk_bytes(skk.as_bytes()).unwrap();
        assert_eq!(
            fresh.lookup_packet(&text(input), limit).unwrap(),
            expected,
            "first lookup: input {input} limit {limit}"
        );
        assert_eq!(
            dictionary.lookup_packet(&text(input), limit).unwrap(),
            expected,
            "input {input} limit {limit}"
        );
    }
    assert_eq!(
        dictionary,
        SkkDictionary::from_skk_bytes(skk.replace("; comment\n", "").as_bytes()).unwrap()
    );
}
