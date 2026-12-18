#![cfg(feature = "opt-in-nodes")]

#[path = "support/mod.rs"]
mod test_host;

use std::{sync::Arc, time::Instant};

use crate::test_host::{
    Candidate, ChoiceOption, Packet, TextMeta,
    node::{CoreError, Inputs, Node, OutputValue, Outputs, RunContext},
    opt_in::learning_rerank::{KIND, LearningRerank},
};
use serde_json::{Value, json};

fn text(value: &str) -> Candidate {
    Candidate::Text {
        text: value.into(),
        meta: None,
    }
}
fn option(value: &str, score: Option<f64>) -> ChoiceOption {
    ChoiceOption {
        value: text(value),
        score,
    }
}
fn data(options: Vec<ChoiceOption>) -> OutputValue {
    OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options })))
}
fn context() -> RunContext<'static> {
    RunContext {
        run_id: 1,
        plan_version: 1,
        node_id: "rerank",
        input: None,
    }
}
fn execute(inputs: &Inputs) -> Result<Outputs, CoreError> {
    LearningRerank.execute(context(), inputs, &json!({}))
}
fn run(
    candidates: Vec<ChoiceOption>,
    learned: Option<Vec<ChoiceOption>>,
) -> Vec<(String, Option<f64>)> {
    let mut inputs: Inputs = [("candidates".into(), data(candidates))].into();
    if let Some(learned) = learned {
        inputs.insert("learned".into(), data(learned));
    }
    let outputs = execute(&inputs).unwrap();
    let OutputValue::Data(packet) = &outputs["out"] else {
        panic!("expected Data")
    };
    packet.validate().unwrap();
    let Candidate::Choice { options } = &packet.root else {
        panic!("expected Choice")
    };
    options
        .iter()
        .map(|option| match &option.value {
            Candidate::Text { text, .. } => (text.clone(), option.score),
            other => (format!("{other:?}"), option.score),
        })
        .collect()
}
fn names(result: &[(String, Option<f64>)]) -> Vec<&str> {
    result.iter().map(|(text, _)| text.as_str()).collect()
}

#[test]
fn matches_all_contract_cases() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../examples/nodes/learning_rerank/contract.json"
    ))
    .unwrap();
    assert_eq!(fixture["kind"], KIND);
    assert_eq!(
        fixture["defaultConfig"],
        LearningRerank.definition().default_config
    );
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 8);
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let mut inputs = Inputs::new();
        for (port, value) in case["inputs"].as_object().unwrap() {
            let value = if value["status"] == "no-output" {
                OutputValue::NoOutput
            } else {
                OutputValue::Data(Arc::new(
                    serde_json::from_value(value["packet"].clone()).unwrap(),
                ))
            };
            inputs.insert(port.clone(), value);
        }
        let result = LearningRerank.execute(
            context(),
            &inputs,
            case.get("config").unwrap_or(&fixture["defaultConfig"]),
        );
        match case["expected"]["status"].as_str().unwrap() {
            "data" => {
                let result = result.unwrap_or_else(|error| panic!("{id}: {error}"));
                let OutputValue::Data(packet) = &result["out"] else {
                    panic!("{id}: expected Data")
                };
                let expected: Packet =
                    serde_json::from_value(case["expected"]["packet"].clone()).unwrap();
                assert_eq!(packet.as_ref(), &expected, "{id}");
            }
            "no-output" => assert!(
                matches!(result.unwrap()["out"], OutputValue::NoOutput),
                "{id}"
            ),
            "error" => assert_eq!(result.unwrap_err().code, case["expected"]["code"], "{id}"),
            other => panic!("unknown fixture status: {other}"),
        }
    }
}

/// 「こうしょう」で「校章」を確定したら、次から「交渉」より前に出る。
#[test]
fn a_committed_candidate_moves_ahead_and_wins_the_score_selection() {
    let candidates = vec![
        option("交渉", Some(90.0)),
        option("高尚", Some(60.0)),
        option("校章", Some(30.0)),
    ];
    let result = run(candidates.clone(), Some(vec![option("校章", Some(1.0))]));
    assert_eq!(names(&result), ["校章", "交渉", "高尚"]);
    assert_eq!(result[0].1, Some(91.0));
    assert_eq!(result[1].1, Some(90.0));
    // 回数の多い順、同じ回数なら元の順。
    let result = run(
        candidates,
        Some(vec![
            option("高尚", Some(2.0)),
            option("校章", Some(5.0)),
            option("交渉", Some(2.0)),
        ]),
    );
    assert_eq!(names(&result), ["校章", "交渉", "高尚"]);
    assert_eq!(
        result.iter().map(|(_, score)| *score).collect::<Vec<_>>(),
        [Some(95.0), Some(92.0), Some(92.0)]
    );
}

#[test]
fn without_learning_the_order_and_scores_stay_as_they_were() {
    let candidates = vec![
        option("降水", Some(90.0)),
        option("香水", None),
        option("洪水", Some(90.0)),
    ];
    let expected: Vec<_> = candidates
        .iter()
        .map(|option| {
            (
                match &option.value {
                    Candidate::Text { text, .. } => text.clone(),
                    _ => unreachable!(),
                },
                option.score,
            )
        })
        .collect();
    assert_eq!(run(candidates.clone(), None), expected);
    assert_eq!(run(candidates.clone(), Some(vec![])), expected);
    let inputs: Inputs = [
        ("candidates".into(), data(candidates.clone())),
        ("learned".into(), OutputValue::NoOutput),
    ]
    .into();
    let OutputValue::Data(packet) = &execute(&inputs).unwrap()["out"] else {
        panic!("expected Data")
    };
    assert_eq!(
        packet.root,
        Candidate::Choice {
            options: candidates
        }
    );
}

#[test]
fn learned_words_not_in_the_candidates_are_never_added() {
    let result = run(
        vec![option("降水", Some(90.0)), option("洪水", Some(80.0))],
        Some(vec![
            option("香水", Some(9.0)),
            option("パスワード", Some(3.0)),
        ]),
    );
    assert_eq!(names(&result), ["降水", "洪水"]);
    assert_eq!(result[0].1, Some(90.0));
}

#[test]
fn duplicates_are_moved_once_and_learned_duplicates_count_once() {
    // 2つの辞書から同じ表記が来ても、前へ出すのは最初の1つだけ。
    let result = run(
        vec![
            option("香水", Some(10.0)),
            option("降水", Some(90.0)),
            option("香水", Some(30.0)),
        ],
        Some(vec![option("香水", Some(1.0)), option("香水", Some(50.0))]),
    );
    assert_eq!(names(&result), ["香水", "降水", "香水"]);
    assert_eq!(result[0].1, Some(91.0));
    assert_eq!(result[2].1, Some(30.0));
}

#[test]
fn unscored_candidates_get_no_scores_and_bad_counts_are_ignored() {
    let result = run(
        vec![option("a", None), option("b", None), option("c", None)],
        Some(vec![
            option("c", Some(1.0)),
            option("b", Some(0.0)),
            option("a", Some(-2.0)),
        ]),
    );
    assert_eq!(
        result,
        [("c".into(), None), ("a".into(), None), ("b".into(), None)]
    );
    // 足すと有限でなくなるときは、元のスコアのまま前へ出す。
    let result = run(
        vec![option("a", Some(f64::MAX)), option("b", Some(1.0))],
        Some(vec![option("b", Some(f64::MAX))]),
    );
    assert_eq!(
        result,
        [("b".into(), Some(1.0)), ("a".into(), Some(f64::MAX))]
    );
}

#[test]
fn metadata_and_nested_values_are_kept() {
    let meta = TextMeta {
        reading: Some("こうすい".into()),
        source_span: None,
    };
    let nested = Candidate::Sequence {
        items: vec![text("香"), text("水")],
    };
    let candidates = vec![
        ChoiceOption {
            value: Candidate::Text {
                text: "降水".into(),
                meta: Some(meta.clone()),
            },
            score: Some(2.0),
        },
        ChoiceOption {
            value: nested.clone(),
            score: Some(1.0),
        },
        ChoiceOption {
            value: Candidate::Text {
                text: "香水".into(),
                meta: Some(meta.clone()),
            },
            score: Some(1.0),
        },
    ];
    let inputs: Inputs = [
        ("candidates".into(), data(candidates)),
        ("learned".into(), data(vec![option("香水", Some(1.0))])),
    ]
    .into();
    let OutputValue::Data(packet) = &execute(&inputs).unwrap()["out"] else {
        panic!("expected Data")
    };
    let Candidate::Choice { options } = &packet.root else {
        panic!("expected Choice")
    };
    assert_eq!(
        options[0].value,
        Candidate::Text {
            text: "香水".into(),
            meta: Some(meta.clone())
        }
    );
    assert_eq!(options[0].score, Some(3.0));
    assert_eq!(
        options[1].value,
        Candidate::Text {
            text: "降水".into(),
            meta: Some(meta)
        }
    );
    assert_eq!(options[2].value, nested);
}

#[test]
fn invalid_inputs_and_configs_are_rejected() {
    for config in [json!(null), json!([]), json!({"boost": 1})] {
        assert_eq!(
            LearningRerank.validate_config(&config).unwrap_err().code,
            "invalid-config"
        );
    }
    assert_eq!(execute(&Inputs::new()).unwrap_err().code, "missing-input");
    let not_choice = OutputValue::Data(Arc::new(Packet::new(text("交渉"))));
    let inputs: Inputs = [("candidates".into(), not_choice.clone())].into();
    assert_eq!(execute(&inputs).unwrap_err().code, "invalid-root");
    let inputs: Inputs = [
        ("candidates".into(), data(vec![option("交渉", None)])),
        ("learned".into(), not_choice),
    ]
    .into();
    assert_eq!(execute(&inputs).unwrap_err().code, "invalid-root");
    let inputs: Inputs = [("candidates".into(), OutputValue::NoOutput)].into();
    assert!(matches!(
        execute(&inputs).unwrap()["out"],
        OutputValue::NoOutput
    ));
}

#[test]
fn a_full_candidate_list_is_reranked_quickly() {
    let candidates: Vec<_> = (0..1024)
        .map(|index| option(&format!("w{index}"), Some(index as f64)))
        .collect();
    let learned: Vec<_> = (0..1024)
        .step_by(3)
        .map(|index| option(&format!("w{index}"), Some(1.0 + index as f64 % 7.0)))
        .collect();
    let started = Instant::now();
    for _ in 0..20 {
        assert_eq!(run(candidates.clone(), Some(learned.clone())).len(), 1024);
    }
    // 打鍵ごとの変換に入るので、デバッグビルドでも1回あたり十分に短いこと。
    assert!(
        started.elapsed().as_millis() < 20 * 50,
        "{:?}",
        started.elapsed()
    );
}

fn run_with(
    candidates: Vec<ChoiceOption>,
    extra: &[(&str, OutputValue)],
) -> Vec<(String, Option<f64>)> {
    let mut inputs: Inputs = [("candidates".into(), data(candidates))].into();
    for (port, value) in extra {
        inputs.insert((*port).into(), value.clone());
    }
    let outputs = execute(&inputs).unwrap();
    let OutputValue::Data(packet) = &outputs["out"] else {
        panic!("expected Data")
    };
    packet.validate().unwrap();
    let Candidate::Choice { options } = &packet.root else {
        panic!("expected Choice")
    };
    options
        .iter()
        .map(|option| match &option.value {
            Candidate::Text { text, .. } => (text.clone(), option.score),
            other => (format!("{other:?}"), option.score),
        })
        .collect()
}

#[test]
fn suppressed_words_are_removed_everywhere_and_learning_cannot_bring_them_back() {
    let result = run_with(
        vec![
            option("降水", Some(90.0)),
            option("洪水", Some(80.0)),
            option("降水", Some(10.0)),
        ],
        &[
            ("learned", data(vec![option("降水", Some(9.0))])),
            ("weights", data(vec![option("降水", Some(5.0))])),
            ("suppressed", data(vec![option("降水", None)])),
        ],
    );
    assert_eq!(result, vec![("洪水".into(), Some(80.0))]);
}

#[test]
fn weights_order_before_learning_and_scores_follow_the_order() {
    let result = run_with(
        vec![
            option("a", Some(5.0)),
            option("b", Some(4.0)),
            option("c", Some(3.0)),
            option("d", Some(2.0)),
        ],
        &[
            (
                "learned",
                data(vec![option("d", Some(100.0)), option("c", Some(1.0))]),
            ),
            (
                "weights",
                data(vec![option("c", Some(1.0)), option("a", Some(-1.0))]),
            ),
        ],
    );
    assert_eq!(names(&result), ["c", "d", "b", "a"]);
    // 前に出た候補は元の最大（5）より上、後ろへ回した候補は元の最小（2）より下。
    let scores: Vec<f64> = result.iter().map(|(_, score)| score.unwrap()).collect();
    assert_eq!(scores, [7.0, 6.0, 4.0, 1.0]);
}

#[test]
fn unscored_candidates_stay_unscored_with_weights_and_no_output_ports_are_ignored() {
    let result = run_with(
        vec![option("x", None), option("y", None)],
        &[
            ("weights", data(vec![option("y", Some(2.0))])),
            ("suppressed", OutputValue::NoOutput),
        ],
    );
    assert_eq!(result, vec![("y".into(), None), ("x".into(), None)]);
    // 重みが 0・非有限のものは無視する。
    let result = run_with(
        vec![option("x", Some(1.0)), option("y", Some(0.5))],
        &[("weights", data(vec![option("y", Some(0.0))]))],
    );
    assert_eq!(
        result,
        vec![("x".into(), Some(1.0)), ("y".into(), Some(0.5))]
    );
}
