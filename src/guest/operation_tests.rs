//! 手書きの `Operation` 読み取りを、従来の派生実装（内部タグ付きenum）と比べる。
use super::*;

/// 従来の派生実装。受け付ける要求と拒む要求、読み取った値を比べる参照。
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "method", rename_all = "camelCase", deny_unknown_fields)]
enum Derived {
    Describe {},
    Validate {
        config: Value,
    },
    Resume {
        config: Value,
        #[serde(deserialize_with = "present")]
        continuation: Value,
        response: service::HttpResponse,
        #[serde(default)]
        resources: BTreeMap<String, Vec<u8>>,
    },
    Prepare {
        config: Value,
        resources: BTreeMap<String, Vec<u8>>,
    },
    Execute {
        config: Value,
        inputs: BTreeMap<String, OldWire>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<InputMode>,
        #[serde(default)]
        resources: BTreeMap<String, Vec<u8>>,
    },
}

/// 従来の入力値と Packet の派生実装。
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
enum OldWire {
    Data { packet: OldPacket },
    NoOutput {},
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OldPacket {
    version: u32,
    root: OldCandidate,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum OldCandidate {
    Text {
        text: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "non_null"
        )]
        meta: Option<crate::TextMeta>,
    },
    Sequence {
        items: Vec<OldCandidate>,
    },
    Choice {
        options: Vec<OldOption>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OldOption {
    value: OldCandidate,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    score: Option<f64>,
}

fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    match Option::<T>::deserialize(deserializer)? {
        Some(value) => Ok(Some(value)),
        None => Err(serde::de::Error::custom("explicit null")),
    }
}

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    Value::deserialize(deserializer)
}

fn outcome<T: serde::de::DeserializeOwned + Serialize>(text: &str) -> Option<Value> {
    serde_json::from_str::<T>(text)
        .ok()
        .map(|value| serde_json::to_value(value).unwrap())
}

#[test]
fn hand_written_reader_accepts_exactly_what_the_derived_reader_accepts() {
    let methods = [
        "\"describe\"",
        "\"validate\"",
        "\"resume\"",
        "\"prepare\"",
        "\"execute\"",
        "\"Execute\"",
        "\"unknown\"",
        "0",
        "4",
        "5",
        "null",
        "{}",
    ];
    // 各キーの値の候補。正しい値と、型や中身の誤った値を混ぜる。
    let values: &[(&str, &[&str])] = &[
        (
            "config",
            &["{}", "{\"path\":\"d.tsv\"}", "null", "[1,2]", "\"x\""],
        ),
        ("continuation", &["null", "{\"step\":1}", "[]", "7"]),
        (
            "response",
            &[
                "{\"status\":200,\"body\":[104,105]}",
                "{\"status\":200}",
                "{\"status\":70000,\"body\":[]}",
                "{\"status\":200,\"body\":[],\"x\":1}",
                "null",
            ],
        ),
        (
            "inputs",
            &[
                "{}",
                "{\"in\":{\"state\":\"noOutput\"}}",
                "{\"in\":{\"state\":\"data\",\"packet\":{\"version\":1,\"root\":{\"type\":\"text\",\"text\":\"か\"}}}}",
                "{\"in\":{\"packet\":{\"version\":1,\"root\":{\"type\":\"text\",\"text\":\"か\"}},\"state\":\"data\"}}",
                "{\"in\":{\"state\":\"noOutput\",\"x\":1}}",
                "{\"in\":{\"state\":\"data\"}}",
                "[]",
                "null",
                "{\"in\":{\"state\":1}}",
                "{\"in\":{\"state\":2}}",
                "{\"in\":{\"state\":-1}}",
                "{\"in\":{\"state\":0,\"packet\":{\"version\":1,\"root\":{\"type\":0,\"text\":\"か\"}}}}",
                "{\"in\":{\"state\":\"noOutput\",\"packet\":{\"version\":1,\"root\":{\"type\":\"text\",\"text\":\"か\"}}}}",
                "{\"in\":{\"state\":\"data\",\"state\":\"data\",\"packet\":{\"version\":1,\"root\":{\"type\":\"text\",\"text\":\"か\"}}}}",
                "{\"in\":[\"data\",[1,[\"text\",\"か\"]]],\"x\":[\"noOutput\"]}",
                "{\"in\":[\"noOutput\",1]}",
                "{\"in\":[\"data\"]}",
                "{\"in\":[1]}",
                "{\"in\":{\"state\":\"data\",\"packet\":{\"version\":1,\"root\":[2,[[{\"type\":1,\"items\":[]},3]]]}}}",
                "{\"in\":{\"state\":\"data\",\"packet\":{\"version\":1,\"root\":{\"type\":\"text\",\"text\":\"か\",\"meta\":null}}}}",
                "{\"in\":{\"state\":\"data\",\"packet\":{\"root\":{\"type\":\"text\",\"text\":\"か\"},\"version\":1,\"x\":0}}}",
                "{\"in\":{\"state\":\"data\",\"packet\":{\"version\":-1,\"root\":{\"type\":\"text\",\"text\":\"か\"}}}}",
                "{\"in\":{\"state\":\"data\",\"packet\":[1]}}",
                "{\"in\":{\"state\":\"data\",\"packet\":[1,{\"type\":\"choice\",\"options\":[{\"value\":{\"type\":\"text\",\"text\":\"a\"},\"score\":1.5}]},2]}}",
            ],
        ),
        (
            "mode",
            &["\"compose\"", "\"finalize\"", "null", "\"other\"", "1"],
        ),
        (
            "resources",
            &[
                "{}",
                "{\"d.tsv\":[114,101,97,100]}",
                "{\"d.tsv\":[],\"e\":[0,255]}",
                "{\"d.tsv\":[256]}",
                "{\"d.tsv\":[1.0]}",
                "{\"d.tsv\":\"abc\"}",
                "null",
            ],
        ),
        ("extra", &["1", "null"]),
    ];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize % bound
    };
    let mut accepted = 0;
    for round in 0..20_000 {
        let mut pairs: Vec<String> = Vec::new();
        let method = next(methods.len());
        if next(12) != 0 {
            pairs.push(format!("\"method\":{}", methods[method]));
        }
        // その変種のキーは多めに、それ以外のキーは少なめに含める。
        let own: &[&str] = match method {
            1 => &["config"],
            2 | 7 => &["config", "continuation", "response", "resources"],
            3 | 8 => &["config", "resources"],
            4 | 5 => &["config", "inputs", "mode", "resources"],
            _ => &[],
        };
        for (key, candidates) in values {
            let include = if own.contains(key) {
                next(8) != 0
            } else {
                next(14) == 0
            };
            if include {
                // 正しい値を多めに選ぶ。
                let index = if next(2) == 0 {
                    0
                } else {
                    next(candidates.len())
                };
                pairs.push(format!("\"{key}\":{}", candidates[index]));
            }
        }
        if next(15) == 0 && !pairs.is_empty() {
            // 同じキーの重複。
            let duplicate = pairs[next(pairs.len())].clone();
            pairs.push(duplicate);
        }
        // キーの順序を入れ替える。
        for index in (1..pairs.len()).rev() {
            pairs.swap(index, next(index + 1));
        }
        let text = if round % 4 == 0 {
            // 並び形式: [method, フィールドの値…]。値はどのキーの候補からも選ぶ。
            let mut elements = vec![methods[method].to_owned()];
            for _ in 0..next(6) {
                let (_, candidates) = values[next(values.len())];
                elements.push(candidates[next(candidates.len())].to_owned());
            }
            format!("[{}]", elements.join(","))
        } else {
            format!("{{{}}}", pairs.join(","))
        };
        let expected = outcome::<Derived>(&text);
        accepted += usize::from(expected.is_some());
        assert_eq!(outcome::<Operation>(&text), expected, "{text}");
        // 要求全体としても同じ結果になる。
        let request = format!(
            "{{\"apiVersion\":1,\"node\":{{\"kind\":\"k\",\"version\":1}},\"operation\":{text}}}"
        );
        assert_eq!(
            serde_json::from_str::<Request>(&request).is_ok(),
            expected.is_some(),
            "{request}"
        );
    }
    assert!(accepted > 1_000, "accepted {accepted}");
}

#[test]
fn sequence_and_non_object_operations_match_the_derived_reader() {
    for text in [
        "[]",
        "[\"describe\"]",
        "[\"describe\",1]",
        "[\"validate\",{}]",
        "[\"validate\"]",
        "[\"validate\",{},1]",
        "[\"prepare\",{},{\"d\":[1,2]}]",
        "[\"prepare\",{}]",
        "[\"execute\",{},{}]",
        "[\"execute\",{},{},\"compose\"]",
        "[\"execute\",{},{},null,{\"d\":[3]}]",
        "[\"execute\",{},{},null,{\"d\":[3]},1]",
        "[\"execute\",{}]",
        "[\"resume\",{},null,{\"status\":200,\"body\":[]}]",
        "[\"resume\",{},null,{\"status\":200,\"body\":[]},{}]",
        "[\"resume\",{},null]",
        "[3,{},{}]",
        "{\"method\":0}",
        "{\"method\":3,\"config\":{},\"resources\":{}}",
        "[\"execute\",null,{\"in\":{\"state\":\"noOutput\"}}]",
        "null",
        "1",
        "\"describe\"",
        "{}",
    ] {
        assert_eq!(
            outcome::<Operation>(text),
            outcome::<Derived>(text),
            "{text}"
        );
    }
}
