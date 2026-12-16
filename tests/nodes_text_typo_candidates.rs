#![cfg(feature = "opt-in-nodes")]

#[path = "support/mod.rs"]
mod test_host;

use std::{collections::BTreeMap, sync::Arc, time::Instant};

use crate::test_host::{
    Candidate, ChoiceOption, Packet,
    node::{CoreError, Inputs, Node, OutputValue, PrepareResources, RunContext},
    opt_in::text_typo_candidates::{
        KIND, Lexicon, MAX_STATES, RANK_PORTS, TextTypoCandidates, TypoModel, default_config,
    },
};
use serde_json::{Value, json};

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
        node_id: "typo",
        input: None,
    }
}
fn config(change: impl FnOnce(&mut Value)) -> Value {
    let mut config = default_config();
    change(&mut config);
    config
}
fn model(config: &Value) -> TypoModel {
    TypoModel::from_config(config).unwrap()
}
fn texts(model: &TypoModel, input: &str) -> Vec<String> {
    model
        .corrections(input)
        .into_iter()
        .map(|c| c.text)
        .collect()
}
fn rank(model: &TypoModel, input: &str, want: &str) -> Option<usize> {
    texts(model, input).iter().position(|t| t == want)
}
fn run(config: &Value, input: OutputValue) -> Result<BTreeMap<String, OutputValue>, CoreError> {
    let inputs: Inputs = [("in".to_owned(), input)].into();
    TextTypoCandidates
        .execute(context(), &inputs, config)
        .map(|outputs| outputs.into_iter().collect())
}
fn data(value: &str) -> OutputValue {
    OutputValue::Data(Arc::new(text(value)))
}
fn choice(output: &OutputValue) -> Vec<(String, f64)> {
    let OutputValue::Data(packet) = output else {
        panic!("expected data");
    };
    let Candidate::Choice { options } = &packet.root else {
        panic!("expected Choice");
    };
    options
        .iter()
        .map(|ChoiceOption { value, score }| {
            let Candidate::Text { text, meta } = value else {
                panic!("expected Text option");
            };
            assert!(meta.is_none());
            (text.clone(), score.unwrap())
        })
        .collect()
}
fn port_text(output: &OutputValue) -> Option<String> {
    match output {
        OutputValue::Data(packet) => match &packet.root {
            Candidate::Text { text, .. } => Some(text.clone()),
            _ => panic!("expected Text"),
        },
        OutputValue::NoOutput => None,
    }
}

#[test]
fn definition_ports_and_default_config_are_explicit() {
    let definition = TextTypoCandidates.definition();
    assert_eq!(definition.kind, KIND);
    assert_eq!(definition.version, 1);
    assert_eq!(definition.default_config, default_config());
    let outputs: Vec<_> = definition.outputs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(outputs, ["out", "r0", "r1", "r2", "r3"]);
    assert!(
        definition
            .outputs
            .iter()
            .chain(definition.inputs.iter().map(|i| &i.port))
            .all(|p| p.language.as_deref() == Some("ja-Latn"))
    );
    TextTypoCandidates
        .validate_config(&default_config())
        .unwrap();
}

/// Issue #143 の5種類の誤入力。生成される候補に正解が含まれることと、
/// 上位3件（r1〜r3 の口）に入るかどうかを記録する。
#[test]
fn five_issue_examples_reach_the_intended_text() {
    let default = model(&default_config());
    let wide = model(&config(|c| c["limit"] = 64.into()));
    // 上位3件に入るもの。
    for (input, want) in [
        ("nihno", "nihon"),            // 隣接打鍵の順序逆転
        ("konnnichiha", "konnichiha"), // 二重打鍵
        ("konnichjiha", "konnichiha"), // 隣接キーの巻き込み
    ] {
        let at = rank(&default, input, want).unwrap_or_else(|| panic!("{input}"));
        assert!(at < 3, "{input}: {want} at {at}");
    }
    // 置換は同じコストの隣接キーが多く、生成だけでは順位を決めきれない（辞書等で評価する前提）。
    assert!(rank(&wide, "konmichiha", "konnichiha").is_some());
    // 打鍵漏れは挿入できる文字が多く、既定コストでは上位64件に入らない。
    // コストを変えると候補・順位が変わる。
    assert_eq!(rank(&wide, "konnchiha", "konnichiha"), None);
    let cheap_omission = model(&config(|c| {
        c["limit"] = 64.into();
        c["costs"]["omission"] = 0.7.into();
    }));
    assert!(rank(&cheap_omission, "konnchiha", "konnichiha").is_some());
}

const DICTIONARY: &[u8] = include_bytes!("../examples/nodes/text_typo_candidates/dictionary.tsv");

fn dictionary_model(change: impl FnOnce(&mut Value)) -> TypoModel {
    let config = config(|c| {
        c["dictionary"] = "dictionary.tsv".into();
        change(c);
    });
    model(&config).with_lexicon(Lexicon::from_tsv_bytes(DICTIONARY).unwrap())
}

/// 辞書を使うと、5種類の誤入力すべてで目的の言葉に届く（4例は最上位の訂正候補、二重打鍵は原文のまま）。
#[test]
fn dictionary_puts_the_intended_word_first_for_all_five_examples() {
    let with_dictionary = dictionary_model(|_| {});
    for (input, want) in [
        ("nihno", "nihon"),
        ("konnichjiha", "konnichiha"),
        ("konmichiha", "konnichiha"),
        ("konnchiha", "konnichiha"),
    ] {
        let found = with_dictionary.corrections(input);
        assert_eq!(
            found.first().map(|c| c.text.as_str()),
            Some(want),
            "{input}: {found:?}"
        );
        // スコアは（辞書で覆える文字数の増加 − 訂正コスト）。
        assert!(found[0].score > 0.0, "{input}: {found:?}");
    }
    let found = with_dictionary.corrections("nihno");
    assert_eq!((found[0].cost, found[0].score), (0.8, 2.2));
    // 二重打鍵の konnnichiha は既定のローマ字表で「こ・ん・に・ち・は」と読めるため、
    // そのままで辞書に載る。訂正は不要で、候補を出さない。
    assert_eq!(with_dictionary.corrections("konnnichiha"), vec![]);
    // 正しい入力は辞書で全部覆えるので、訂正候補を出さない。
    for input in ["nihon", "konnichiha", "komichi"] {
        assert_eq!(with_dictionary.corrections(input), vec![], "{input}");
    }
    // 辞書の言葉が増えない候補は出さない（辞書にない言葉は訂正しない）。
    assert_eq!(with_dictionary.corrections("sakura"), vec![]);
}

#[test]
fn dictionary_works_inside_a_longer_sentence_and_on_unfinished_words() {
    let with_dictionary = dictionary_model(|_| {});
    // 辞書にない助詞などに囲まれていても、辞書の言葉が増える訂正を選ぶ。
    let found = with_dictionary.corrections("watashihanihnodesu");
    assert_eq!(found[0].text, "watashihanihondesu", "{found:?}");
    // 末尾の打ちかけ（読みの途中）は覆えているとみなし、訂正しない。
    assert_eq!(with_dictionary.corrections("konni"), vec![]);
    assert_eq!(with_dictionary.corrections("nihonnokonnic"), vec![]);
    // 打ちかけの途中の誤入力は直す。
    let found = with_dictionary.corrections("konnichj");
    assert_eq!(found[0].text, "konnichi", "{found:?}");
    // 覆える文字数（かな）。末尾だけは読みの接頭辞を数える。
    let lexicon = Lexicon::from_tsv_bytes(DICTIONARY).unwrap();
    let kana = |s: &str| s.chars().collect::<Vec<_>>();
    assert_eq!(lexicon.coverage(&kana("にほんのこみち")), 6);
    assert_eq!(lexicon.coverage(&kana("こんにち")), 4);
    assert_eq!(lexicon.coverage(&kana("こんにちのは")), 0);
    assert_eq!(lexicon.romaji_coverage(&kana("nihonha")), 3);
    // limit は辞書で絞った後に効く。
    let one = dictionary_model(|c| c["limit"] = 1.into());
    assert_eq!(one.corrections("konmichiha").len(), 1);
}

#[test]
fn dictionary_requires_prepare_and_reports_resource_errors() {
    let with_path = config(|c| c["dictionary"] = "dictionary.tsv".into());
    TextTypoCandidates.validate_config(&with_path).unwrap();
    let error = run(&with_path, data("nihno")).unwrap_err();
    assert_eq!(error.code, "dictionary-not-prepared");
    for bad in [
        json!(""),
        json!(5),
        json!(["dictionary.tsv"]),
        json!("a\u{0}b"),
    ] {
        let bad = config(|c| c["dictionary"] = bad.clone());
        assert_eq!(
            TextTypoCandidates.validate_config(&bad).unwrap_err().code,
            "invalid-config"
        );
    }
    struct Fails(&'static str);
    impl PrepareResources for Fails {
        fn read(&mut self, _: &str, _: usize) -> Result<Arc<[u8]>, CoreError> {
            Err(CoreError::new(self.0, "fails"))
        }
    }
    for (code, want) in [
        ("resource-unavailable", "dictionary-path"),
        ("resource-limit", "dictionary-limit"),
        ("resource-read", "dictionary-read"),
    ] {
        let error = TextTypoCandidates
            .prepare(&with_path, &mut Fails(code))
            .err()
            .unwrap();
        assert_eq!(error.code, want);
    }
    struct Broken;
    impl PrepareResources for Broken {
        fn read(&mut self, _: &str, _: usize) -> Result<Arc<[u8]>, CoreError> {
            Ok(Arc::from(b"not a dictionary".as_slice()))
        }
    }
    assert!(TextTypoCandidates.prepare(&with_path, &mut Broken).is_err());
}

#[test]
fn layout_and_directed_costs_change_candidates_and_order() {
    let qwerty = model(&default_config());
    let dvorak = model(&config(|c| c["layout"] = "dvorak".into()));
    let onishi = model(&config(|c| c["layout"] = "onishi".into()));
    let a = texts(&qwerty, "konmichiha");
    let b = texts(&dvorak, "konmichiha");
    let c = texts(&onishi, "konmichiha");
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_ne!(b, c);
    // 直接指定は方向付き: n のつもりで m を押した（n→m）を安くすると訂正が先頭に来る。
    let directed = model(&config(|c| {
        c["pairs"] = json!([{"intended":"n","typed":"m","cost":0.1}])
    }));
    let found = directed.corrections("konmichiha");
    // 同じ近さは巻き込み（n の隣の余分な m）にも効くので、m を消す候補（0.8×0.1）が先頭。
    assert_eq!((found[0].text.as_str(), found[0].cost), ("konichiha", 0.08));
    assert_eq!((found[1].text.as_str(), found[1].cost), ("konnichiha", 0.1));
    // 逆向き（m のつもりで n）は konnichiha → konmichiha を安くするが、その逆は変えない。
    let reverse = model(&config(|c| {
        c["pairs"] = json!([{"intended":"m","typed":"n","cost":0.1}])
    }));
    assert_eq!(
        rank(&reverse, "konmichiha", "konnichiha"),
        rank(&qwerty, "konmichiha", "konnichiha")
    );
    assert_eq!(reverse.corrections("konnichiha")[0].text, "konmichiha");
}

#[test]
fn models_without_physical_distance_and_custom_coordinates_are_supported() {
    // 座標なし: 直接指定だけのモデル（同じ指の別関節など、距離で表せない配列向け）。
    let pairs_only = model(&config(|c| {
        c["layout"] = "none".into();
        c["units"] = "none".into();
        c["pairs"] = json!([{"intended":"x","typed":"q","cost":0.3}]);
    }));
    let found = pairs_only.corrections("aqb");
    assert_eq!(found[0].text, "axb");
    assert_eq!(found[0].cost, 0.3);
    // 置換は直接指定した方向だけ（x のつもりで q）。逆向きは出さない。
    assert!(!texts(&pairs_only, "axb").contains(&"aqb".to_owned()));
    // 独自座標。
    let custom = model(&config(|c| {
        c["layout"] = "custom".into();
        c["units"] = "none".into();
        c["keys"] = json!({"a":[0,0],"b":[1,0],"c":[5,0]});
    }));
    let found = texts(&custom, "ca");
    assert!(found.contains(&"cb".to_owned()));
    assert!(!found.contains(&"aa".to_owned()), "c is not near a");
}

#[test]
fn original_is_always_first_and_correct_input_is_kept() {
    let outputs = run(&default_config(), data("konnichiha")).unwrap();
    let options = choice(&outputs["out"]);
    assert_eq!(options[0], ("konnichiha".to_owned(), 0.0));
    assert!(
        options[1..]
            .iter()
            .all(|(t, s)| t != "konnichiha" && *s < 0.0)
    );
    assert!(options.len() <= 1 + 16);
    // スコアは降順（コストの昇順）で、同点は文字列順。
    for pair in options[1..].windows(2) {
        assert!(pair[0].1 > pair[1].1 || (pair[0].1 == pair[1].1 && pair[0].0 < pair[1].0));
    }
    assert_eq!(port_text(&outputs["r0"]).as_deref(), Some("konnichiha"));
    for (rank, port) in RANK_PORTS.iter().enumerate().skip(1) {
        assert_eq!(port_text(&outputs[*port]), Some(options[rank].0.clone()));
    }
}

#[test]
fn disabled_correction_matches_the_original_and_ports_report_no_output() {
    for config in [
        config(|c| c["maxEdits"] = 0.into()),
        config(|c| c["maxLength"] = 3.into()),
    ] {
        let outputs = run(&config, data("nihno")).unwrap();
        assert_eq!(choice(&outputs["out"]), [("nihno".to_owned(), 0.0)]);
        assert_eq!(port_text(&outputs["r0"]).as_deref(), Some("nihno"));
        for port in &RANK_PORTS[1..] {
            assert!(matches!(outputs[*port], OutputValue::NoOutput));
        }
    }
    // 空入力は原文（空Text）だけ。NoOutput とは区別する。
    let outputs = run(&default_config(), data("")).unwrap();
    assert_eq!(choice(&outputs["out"]), [(String::new(), 0.0)]);
    assert_eq!(port_text(&outputs["r0"]).as_deref(), Some(""));
    assert!(matches!(outputs["r1"], OutputValue::NoOutput));
}

#[test]
fn unregistered_keys_mixed_text_and_unicode_are_preserved() {
    let model = model(&default_config());
    // 単位にない文字（かな・漢字・絵文字・記号）は訂正候補へ新しく持ち込まない。
    for input in ["nihno日本", "日本😀nihno", "nihno、", "NIHNO"] {
        for found in texts(&model, input) {
            let stray = |t: &str| {
                t.chars()
                    .filter(|c| !c.is_ascii_alphabetic() && *c != '\'')
                    .collect::<String>()
            };
            assert_eq!(stray(&found), stray(input), "{input} -> {found}");
        }
    }
    assert!(texts(&model, "nihno日本").contains(&"nihon日本".to_owned()));
    // 大文字は配列に未登録のキーとして扱う（置換しない）が、順序逆転は配列に依存しない。
    assert!(texts(&model, "NIHNO").contains(&"NIHON".to_owned()));
    // サロゲートペアを含む入力でもコードポイント単位で扱う。
    let outputs = run(&default_config(), data("😀nihno")).unwrap();
    assert_eq!(choice(&outputs["out"])[0].0, "😀nihno");
    assert!(choice(&outputs["out"]).iter().any(|(t, _)| t == "😀nihon"));
}

#[test]
fn incomplete_romaji_at_the_end_is_valid_and_protect_tail_keeps_it() {
    let model_default = model(&default_config());
    // 入力途中の末尾（ky）は単位の途中として妥当。
    assert!(texts(&model_default, "nihnoky").contains(&"nihonky".to_owned()));
    let protected = model(&config(|c| c["protectTail"] = 2.into()));
    for found in texts(&protected, "konnichiky") {
        assert!(found.ends_with("ky"), "{found}");
    }
}

#[test]
fn two_edits_are_bounded_and_deterministic() {
    let two = model(&config(|c| {
        c["maxEdits"] = 2.into();
        c["maxCost"] = 3.into();
        c["limit"] = 64.into();
    }));
    let found = two.corrections("nihnoo");
    assert!(
        found.iter().any(|c| c.text == "nihon"),
        "transposition + doubled"
    );
    assert!(found.len() <= 64);
    assert_eq!(found, two.corrections("nihnoo"));
    // 長い入力でも探索件数の上限で止まり、時間内に終わる。
    let long = "konnichihawatashihanihonnnogakuseidesu";
    let start = Instant::now();
    let found = two.corrections(long);
    assert!(found.len() <= 64);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    const _: () = assert!(MAX_STATES >= 1000);
}

#[test]
fn prepared_and_direct_execution_agree_and_input_is_not_changed() {
    let config = default_config();
    let input = data("konmichiha");
    let inputs: Inputs = [("in".to_owned(), input.clone())].into();
    struct NoResources;
    impl PrepareResources for NoResources {
        fn read(&mut self, _: &str, _: usize) -> Result<Arc<[u8]>, CoreError> {
            panic!("this node reads no resources")
        }
    }
    let mut resources = NoResources;
    let prepared = TextTypoCandidates
        .prepare(&config, &mut resources as &mut dyn PrepareResources)
        .unwrap()
        .unwrap();
    let a = prepared.execute(context(), &inputs).unwrap();
    let b = TextTypoCandidates
        .execute(context(), &inputs, &config)
        .unwrap();
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
    assert_eq!(format!("{:?}", inputs["in"]), format!("{input:?}"));
}

#[test]
fn no_output_errors_and_invalid_inputs() {
    let outputs = run(&default_config(), OutputValue::NoOutput).unwrap();
    assert_eq!(outputs.len(), 5);
    assert!(outputs.values().all(|v| matches!(v, OutputValue::NoOutput)));
    let choice_root = Packet::new(Candidate::Choice { options: vec![] });
    assert_eq!(
        run(&default_config(), OutputValue::Data(Arc::new(choice_root)))
            .unwrap_err()
            .code,
        "invalid-root"
    );
    let bad = Packet::new(Candidate::Choice {
        options: vec![ChoiceOption {
            value: text("a").root,
            score: Some(f64::NAN),
        }],
    });
    assert_eq!(
        run(&default_config(), OutputValue::Data(Arc::new(bad)))
            .unwrap_err()
            .code,
        "invalid-packet"
    );
    let inputs: Inputs = BTreeMap::new().into_iter().collect();
    assert_eq!(
        TextTypoCandidates
            .execute(context(), &inputs, &default_config())
            .unwrap_err()
            .code,
        "missing-input"
    );
}

#[test]
fn invalid_configurations_are_rejected() {
    let cases: Vec<Value> = vec![
        json!({}),
        json!([]),
        config(|c| {
            c.as_object_mut().unwrap().remove("limit");
        }),
        config(|c| c["extra"] = 1.into()),
        config(|c| c["layout"] = "azerty".into()),
        config(|c| c["keys"] = json!({"a":[0,0]})),
        config(|c| {
            c["layout"] = "custom".into();
        }),
        config(|c| {
            c["layout"] = "custom".into();
            c["keys"] = json!({"ab":[0,0]});
        }),
        config(|c| {
            c["layout"] = "custom".into();
            c["keys"] = json!({"a":[0]});
        }),
        config(|c| c["pairs"] = json!([{"intended":"a","typed":"a","cost":1}])),
        config(|c| c["pairs"] = json!([{"intended":"a","typed":"b","cost":0}])),
        config(|c| c["pairs"] = json!([{"intended":"a","typed":"b"}])),
        config(|c| {
            c["pairs"] =
                json!([{"intended":"a","typed":"b","cost":1},{"intended":"a","typed":"b","cost":2}])
        }),
        config(|c| c["neighborDistance"] = 0.into()),
        config(|c| c["costs"]["doubled"] = (-1).into()),
        config(|c| {
            c["costs"].as_object_mut().unwrap().remove("intrusion");
        }),
        config(|c| c["units"] = "kana".into()),
        config(|c| c["units"] = json!([])),
        config(|c| c["units"] = json!(["ka", "KA"])),
        config(|c| c["units"] = json!(["toolongunit"])),
        config(|c| c["maxEdits"] = 3.into()),
        config(|c| c["maxCost"] = (-0.5).into()),
        config(|c| c["limit"] = 0.into()),
        config(|c| c["limit"] = 65.into()),
        config(|c| c["maxLength"] = 0.into()),
        config(|c| c["protectTail"] = 17.into()),
        config(|c| c["limit"] = 1.5.into()),
    ];
    for case in cases {
        assert_eq!(
            TextTypoCandidates.validate_config(&case).unwrap_err().code,
            "invalid-config",
            "{case}"
        );
        assert_eq!(
            run(&case, data("a")).unwrap_err().code,
            "invalid-config",
            "{case}"
        );
    }
    // 単位を独自に並べたモデル。
    let custom_units = model(&config(|c| c["units"] = json!(["ab", "c"])));
    assert!(texts(&custom_units, "ba").contains(&"ab".to_owned()));
}

mod graph {
    use super::*;
    use crate::test_host::{
        builtins::register_builtin_nodes,
        graph::{ExecutionPlan, Graph},
        node::{InputMode, Registry, RuntimeInput},
        runtime::Engine,
    };

    struct Memory(Arc<[u8]>);
    impl PrepareResources for Memory {
        fn read(&mut self, reference: &str, _: usize) -> Result<Arc<[u8]>, CoreError> {
            assert_eq!(reference, "dictionary.tsv");
            Ok(self.0.clone())
        }
    }

    fn engine(typo_config: Option<Value>) -> Engine {
        let mut registry = Registry::new();
        register_builtin_nodes(&mut registry).unwrap();
        crate::test_host::opt_in::register(&mut registry).unwrap();
        let mut graph: Value = serde_json::from_str(include_str!(
            "../examples/nodes/text_typo_candidates/typo-graph.json"
        ))
        .unwrap();
        if let Some(config) = typo_config {
            graph["nodes"][1]["config"] = config;
        }
        let graph = Graph::from_json(&graph.to_string()).unwrap();
        let mut memory = Memory(Arc::from(
            include_bytes!("../examples/nodes/text_typo_candidates/dictionary.tsv").as_slice(),
        ));
        Engine::new(ExecutionPlan::compile_with_resources(&graph, &registry, &mut memory).unwrap())
    }

    fn convert(engine: &mut Engine, revision: u64, input: &str) -> Option<String> {
        let report = engine
            .run_with_input(&RuntimeInput {
                revision,
                text: input.into(),
                mode: InputMode::Finalize,
            })
            .unwrap();
        assert!(report.succeeded(), "{}", report.to_json().unwrap());
        report
            .packet("text", "out")
            .map(|packet| match &packet.root {
                Candidate::Text { text, .. } => text.clone(),
                _ => panic!("expected Text"),
            })
    }

    /// 例のグラフ: 原文と上位3件の訂正をそれぞれローマ字→辞書へ通し、順位ごとの減点を
    /// 足してから1つの Choice にまとめて選ぶ。
    #[test]
    fn example_graph_converts_typos_and_keeps_correct_input() {
        let mut engine = engine(None);
        assert_eq!(
            convert(&mut engine, 1, "konnichiha").as_deref(),
            Some("今日は")
        );
        assert_eq!(convert(&mut engine, 2, "nihon").as_deref(), Some("日本"));
        assert_eq!(convert(&mut engine, 3, "nihno").as_deref(), Some("日本"));
        assert_eq!(
            convert(&mut engine, 4, "konnnichiha").as_deref(),
            Some("今日は")
        );
        assert_eq!(
            convert(&mut engine, 5, "konnichjiha").as_deref(),
            Some("今日は")
        );
        // 原文が辞書にあれば、訂正候補より原文が優先される（減点のため）。
        assert_eq!(convert(&mut engine, 6, "komichi").as_deref(), Some("小道"));
        // 辞書を使うので、置換・打ち漏れも直る。
        assert_eq!(
            convert(&mut engine, 7, "konmichiha").as_deref(),
            Some("今日は")
        );
        assert_eq!(
            convert(&mut engine, 8, "konnchiha").as_deref(),
            Some("今日は")
        );
    }

    #[test]
    fn disabling_correction_restores_the_plain_conversion() {
        let mut engine = engine(Some(config(|c| c["maxEdits"] = 0.into())));
        assert_eq!(convert(&mut engine, 1, "nihon").as_deref(), Some("日本"));
        // 訂正なしでは、辞書の未知語として原文のかながそのまま残る（元の変換と同じ）。
        assert_eq!(convert(&mut engine, 2, "nihno").as_deref(), Some("にhの"));
    }

    /// 速度の比較（手動実行用）: 1文字ずつ打つ逐次入力で、例のグラフ1回分の時間を測る。
    /// `cargo test --release --all-features --test nodes_text_typo_candidates -- --ignored --nocapture`
    #[test]
    #[ignore = "timing report; run manually"]
    fn timing_report_with_and_without_correction() {
        let sentence = "konnichihawatashihanihonnnogakuseidesukyouhaiitenkidesune";
        let with_dictionary = |edits: u64| {
            config(|c| {
                c["maxEdits"] = edits.into();
                c["dictionary"] = "dictionary.tsv".into();
            })
        };
        let cases = [
            ("maxEdits=0", Some(config(|c| c["maxEdits"] = 0.into()))),
            ("maxEdits=1 no dictionary", Some(default_config())),
            ("maxEdits=1 dictionary", Some(with_dictionary(1))),
            ("maxEdits=2 dictionary", Some(with_dictionary(2))),
        ];
        for (name, typo_config) in cases {
            let mut engine = engine(typo_config);
            let mut times = Vec::new();
            let mut revision = 0;
            for _round in 0..5 {
                for end in 1..=sentence.len() {
                    revision += 1;
                    let start = Instant::now();
                    convert(&mut engine, revision, &sentence[..end]);
                    times.push(start.elapsed().as_secs_f64() * 1000.0);
                }
            }
            times.sort_by(f64::total_cmp);
            let at = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
            println!(
                "{name}: runs={} P50={:.3}ms P95={:.3}ms P99={:.3}ms max={:.3}ms",
                times.len(),
                at(0.50),
                at(0.95),
                at(0.99),
                times[times.len() - 1]
            );
        }
    }
}
