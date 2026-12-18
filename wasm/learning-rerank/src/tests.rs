use super::*;
use diy_ime2_nodes::{Candidate, ChoiceOption, Packet, node::OutputValue};
use std::sync::Arc;

#[test]
fn release_definition_matches_guest() {
    let expected: Value = serde_json::from_str(include_str!("../definition.json")).unwrap();
    assert_eq!(serde_json::to_value(Rerank.definition()).unwrap(), expected);
    Rerank.validate_config(&expected["defaultConfig"]).unwrap();
}

#[test]
fn the_guest_moves_a_committed_candidate_ahead() {
    let choice = |rows: &[(&str, f64)]| {
        OutputValue::Data(Arc::new(Packet::new(Candidate::Choice {
            options: rows
                .iter()
                .map(|(text, score)| ChoiceOption {
                    value: Candidate::Text {
                        text: (*text).into(),
                        meta: None,
                    },
                    score: Some(*score),
                })
                .collect(),
        })))
    };
    let inputs: Inputs = [
        (
            "candidates".into(),
            choice(&[("交渉", 90.0), ("高尚", 60.0), ("校章", 30.0)]),
        ),
        ("learned".into(), choice(&[("校章", 1.0)])),
    ]
    .into();
    let outputs = learning_rerank::execute(&inputs, &serde_json::json!({})).unwrap();
    let OutputValue::Data(packet) = &outputs["out"] else {
        panic!("expected Data")
    };
    let Candidate::Choice { options } = &packet.root else {
        panic!("expected Choice")
    };
    let first = &options[0];
    assert_eq!(
        first.value,
        Candidate::Text {
            text: "校章".into(),
            meta: None
        }
    );
    assert_eq!(first.score, Some(91.0));
}
