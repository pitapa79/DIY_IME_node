use super::*;
use diy_ime2_nodes::nodes::dictionary_exact::ExactDictionary;

#[test]
fn release_definition_matches_guest() {
    let expected: Value = serde_json::from_str(include_str!("../definition.json")).unwrap();
    assert_eq!(serde_json::to_value(Merge.definition()).unwrap(), expected);
    Merge.validate_config(&expected["defaultConfig"]).unwrap();
}

fn search(rows: &str, key: &str) -> OutputValue {
    let tsv = format!("reading\tsurface\tweight\n{rows}");
    let dict = ExactDictionary::from_tsv_bytes(tsv.as_bytes()).unwrap();
    let query = Packet::new(Candidate::Text {
        text: key.into(),
        meta: None,
    });
    OutputValue::Data(Arc::new(dict.lookup_packet(&query).unwrap()))
}
fn run(results: Vec<OutputValue>) -> Vec<(String, Option<f64>)> {
    let n = results.len();
    let inputs = PORTS.into_iter().map(String::from).zip(results).collect();
    let OutputValue::Data(packet) = combine(&inputs, n).unwrap() else {
        panic!()
    };
    let Candidate::Choice { options } = &packet.root else {
        panic!()
    };
    options
        .iter()
        .map(|o| {
            let Candidate::Text { text, .. } = &o.value else {
                panic!()
            };
            (text.clone(), o.score)
        })
        .collect()
}
#[test]
fn file_order_first_score_and_distinct_vocabulary() {
    let g = search("ご\t語\t-1\nご\t五\t0\n", "ご");
    let s = search("ご\t語\t99\nご\t碁\t4\n", "ご");
    assert_eq!(
        run(vec![g.clone()]),
        [("語".into(), Some(-1.)), ("五".into(), Some(0.))]
    );
    assert_eq!(
        run(vec![g.clone(), s.clone()]),
        [
            ("語".into(), Some(-1.)),
            ("五".into(), Some(0.)),
            ("碁".into(), Some(4.))
        ]
    );
    assert_eq!(run(vec![s, g])[0].1, Some(99.));
}
#[test]
fn misses_are_not_hits() {
    for key in ["", "あ"] {
        let miss = search("", key);
        assert_eq!(run(vec![miss; 4]), [(key.into(), None)]);
    }
    let hit = search("あ\tあ\t0\n", "あ");
    let miss = search("", "あ");
    assert_eq!(
        run(vec![miss.clone(), hit, miss]),
        [("あ".into(), Some(0.))]
    );
}
#[test]
fn cap_is_applied_after_dedup_and_late_errors_still_fail() {
    let rows = |start| {
        (start..start + 40)
            .map(|i| format!("a\t{i}\t1\n"))
            .collect::<String>()
    };
    let a = search(&rows(0), "a");
    let b = search(&rows(30), "a");
    let result = run(vec![a.clone(), b.clone()]);
    assert_eq!(result.len(), 64);
    assert_eq!(result[63].0, "63");
    let inputs = [
        ("a".into(), a),
        ("b".into(), b),
        ("c".into(), OutputValue::NoOutput),
    ]
    .into();
    assert!(combine(&inputs, 3).is_err());
}
#[test]
fn missing_inconsistent_and_invalid_are_rejected() {
    for v in [
        json!({}),
        json!({"count":0}),
        json!({"count":5}),
        json!({"count":1,"x":2}),
    ] {
        assert!(Merge.validate_config(&v).is_err());
    }
    for n in 1..=4 {
        assert_eq!(count(&json!({"count":n})).unwrap(), n);
    }
    let inputs = [("a".into(), search("", "a")), ("b".into(), search("", "b"))].into();
    for n in 1..=3 {
        assert!(combine(&inputs, n).is_err());
    }
    let absent = [("a".into(), OutputValue::NoOutput)].into();
    assert!(matches!(combine(&absent, 1), Ok(OutputValue::NoOutput)));
}
