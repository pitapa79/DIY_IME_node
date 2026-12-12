//! 実験ノード `text.zenzai-convert`（opt-in、未採用）。
//!
//! Zenzai 型のかな漢字変換。辞書などが作った下書きを、本体のローカル推論（`inference.use`、
//! 束縛 `zenz`）で zenz モデルに検証させ、食い違った所からだけモデルに続きを生成させる。
//! 推論は本体の隔離されたWorkerで行い、このノードは要求を組み立てて応答を読むだけ。
//!
//! 流れ（1回の実行で最大2回の推論）
//! 1. 下書きがあれば `verify`。すべてのトークンが一致すれば下書きを採用する。
//! 2. 食い違いがあれば、一致した部分＋モデルの修正を接頭にして `generate`。
//! 3. 下書きがなければ `generate`。
//!
//! 推論の応答がエラーなら下書きを、下書きもなければ読みをそのまま出す（変換を止めない）。
//! 推論そのものの失敗・期限切れは本体がエラーとして扱い、グラフ側の分岐で制御できる。

use diy_ime2_nodes::{
    Candidate, ChoiceOption, Packet,
    guest::service::{HttpResponse, NetworkCall, ServiceContext, ServiceNode, ServiceStep},
    node::{
        CoreError, InputPort, Inputs, NodeDefinition, OutputValue, Outputs, Port, RootConstraint,
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub const KIND: &str = "text.zenzai-convert";
/// マニフェストの `inference.use` と一致させる束縛名。
pub const BINDING: &str = "zenz";
const INPUT_TAG: char = '\u{EE00}';
const OUTPUT_TAG: char = '\u{EE01}';
const CONTEXT_TAG: char = '\u{EE02}';
/// zenz v3 が左文脈として使う最大の文字数（azooKey の既定値に合わせる）。
const MAX_CONTEXT_CHARS: usize = 40;
const MAX_READING_CHARS: usize = 256;

#[derive(Default)]
pub struct ZenzaiConvert;

fn failure(code: &str, message: &str) -> CoreError {
    CoreError::new(code, message)
}

/// ひらがなをカタカナにする（zenz の読みはカタカナ）。それ以外の文字はそのまま。
pub fn to_katakana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' | '\u{309D}' | '\u{309E}' => {
                char::from_u32(c as u32 + 0x60).unwrap_or(c)
            }
            _ => c,
        })
        .collect()
}

/// zenz v3 の変換プロンプト。読みの空白は全角空白に、改行は取り除く（azooKey と同じ前処理）。
pub fn prompt(reading: &str, context: &str) -> String {
    let clean = |text: &str| -> String {
        text.chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .map(|c| if c == ' ' { '\u{3000}' } else { c })
            .collect()
    };
    let mut prompt = String::new();
    let context = clean(context);
    if !context.is_empty() {
        let skip = context.chars().count().saturating_sub(MAX_CONTEXT_CHARS);
        prompt.push(CONTEXT_TAG);
        prompt.extend(context.chars().skip(skip));
    }
    prompt.push(INPUT_TAG);
    prompt.push_str(&clean(&to_katakana(reading)));
    prompt.push(OUTPUT_TAG);
    prompt
}

fn text_input(inputs: &Inputs, port: &str) -> Result<Option<String>, CoreError> {
    match inputs.get(port) {
        None | Some(OutputValue::NoOutput) => Ok(None),
        Some(OutputValue::Data(packet)) => match &packet.root {
            Candidate::Text { text, .. } => Ok(Some(text.clone())),
            _ => Err(failure("zenzai-input", "text input required")),
        },
    }
}

fn text(text: &str) -> OutputValue {
    OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
        text: text.into(),
        meta: None,
    })))
}

/// 出力：`out` は選ばれた変換、`candidates` はモデルの結果と下書き（重複なし）。
fn outputs(best: &str, score: Option<f64>, draft: Option<&str>) -> ServiceStep {
    let mut options = vec![ChoiceOption {
        value: Candidate::Text {
            text: best.into(),
            meta: None,
        },
        score,
    }];
    if let Some(draft) = draft.filter(|draft| !draft.is_empty() && *draft != best) {
        options.push(ChoiceOption {
            value: Candidate::Text {
                text: draft.into(),
                meta: None,
            },
            score: None,
        });
    }
    let mut values: Outputs = BTreeMap::new();
    values.insert("out".into(), text(best));
    values.insert(
        "candidates".into(),
        OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options }))),
    );
    ServiceStep::Outputs(values)
}

fn call(request: Value, continuation: Value) -> Result<ServiceStep, CoreError> {
    Ok(ServiceStep::Network(NetworkCall {
        binding: BINDING.into(),
        body: serde_json::to_vec(&request)
            .map_err(|_| failure("zenzai-request", "request encoding failed"))?,
        continuation,
    }))
}

fn generate(
    prompt: &str,
    prefix: &str,
    max_tokens: u64,
    draft: Option<&str>,
) -> Result<ServiceStep, CoreError> {
    call(
        json!({"method":"generate","prompt":prompt,"prefix":prefix,"maxTokens":max_tokens}),
        json!({"step":"generate","prefix":prefix,"draft":draft}),
    )
}

impl ServiceNode for ZenzaiConvert {
    fn definition(&self) -> NodeDefinition {
        let mut definition = NodeDefinition::new(
            KIND,
            1,
            vec![
                InputPort::required(Port::packet("reading").with_root(RootConstraint::Text)),
                InputPort::optional(Port::packet("draft").with_root(RootConstraint::Text)),
                InputPort::optional(Port::packet("context").with_root(RootConstraint::Text)),
            ],
            vec![
                Port::packet("out").with_root(RootConstraint::Text),
                Port::packet("candidates").with_root(RootConstraint::Choice),
            ],
        );
        definition.config_schema = json!({
            "type":"object","additionalProperties":false,
            "properties":{"maxTokens":{"type":"integer","minimum":1,"maximum":256}}
        });
        definition.default_config = json!({"maxTokens":64});
        definition
    }

    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        let object = config
            .as_object()
            .ok_or_else(|| failure("invalid-config", "object required"))?;
        if object.keys().any(|key| key != "maxTokens")
            || object
                .get("maxTokens")
                .is_some_and(|value| !value.as_u64().is_some_and(|n| (1..=256).contains(&n)))
        {
            return Err(failure("invalid-config", "maxTokens must be 1..=256"));
        }
        Ok(())
    }

    fn execute(
        &self,
        config: &Value,
        inputs: &Inputs,
        _context: ServiceContext<'_>,
    ) -> Result<ServiceStep, CoreError> {
        let reading = text_input(inputs, "reading")?.unwrap_or_default();
        if reading.is_empty() {
            return Ok(outputs("", None, None));
        }
        if reading.chars().count() > MAX_READING_CHARS {
            return Err(failure("zenzai-input", "reading is too long"));
        }
        let draft = text_input(inputs, "draft")?.filter(|draft| !draft.is_empty());
        let context = text_input(inputs, "context")?.unwrap_or_default();
        let prompt = prompt(&reading, &context);
        let max_tokens = config
            .get("maxTokens")
            .and_then(Value::as_u64)
            .unwrap_or(64);
        match draft {
            Some(draft) => call(
                json!({"method":"verify","prompt":prompt,"candidate":draft}),
                json!({"step":"verify","prompt":prompt,"draft":draft,"reading":reading,"maxTokens":max_tokens}),
            ),
            None => call(
                json!({"method":"generate","prompt":prompt,"prefix":"","maxTokens":max_tokens}),
                json!({"step":"generate","prefix":"","draft":null,"reading":reading}),
            ),
        }
    }

    fn resume(
        &self,
        _config: &Value,
        continuation: Value,
        response: HttpResponse,
        _context: ServiceContext<'_>,
    ) -> Result<ServiceStep, CoreError> {
        let draft = continuation["draft"].as_str();
        let reading = continuation["reading"].as_str().unwrap_or("");
        // 推論の応答が使えない場合は、下書き（なければ読み）をそのまま出す。
        let fallback = || outputs(draft.unwrap_or(reading), None, draft);
        if response.status != 200 {
            return Ok(fallback());
        }
        let Ok(reply) = serde_json::from_slice::<Value>(&response.body) else {
            return Ok(fallback());
        };
        match (continuation["step"].as_str(), reply["result"].as_str()) {
            (Some("verify"), Some("verify")) => {
                let draft = draft.ok_or_else(|| failure("zenzai-state", "verify needs a draft"))?;
                let tokens = reply["tokens"].as_array().cloned().unwrap_or_default();
                let score: f64 = tokens
                    .iter()
                    .filter_map(|token| token["logprob"].as_f64())
                    .sum::<f64>()
                    + reply["endLogprob"].as_f64().unwrap_or(0.0);
                let Some(mismatch) = reply["firstMismatch"].as_u64().map(|n| n as usize) else {
                    return Ok(outputs(draft, Some(score), Some(draft)));
                };
                // 一致した部分と、モデルが選んだ修正を接頭にして続きを生成する。
                let mut prefix: String = tokens
                    .iter()
                    .take(mismatch)
                    .filter_map(|token| token["piece"].as_str())
                    .collect();
                if let Some(expected) = tokens
                    .get(mismatch)
                    .and_then(|token| token["expected"].as_str())
                {
                    prefix.push_str(expected);
                }
                let prompt = continuation["prompt"]
                    .as_str()
                    .ok_or_else(|| failure("zenzai-state", "prompt missing"))?;
                let max_tokens = continuation["maxTokens"].as_u64().unwrap_or(64);
                let step = generate(prompt, &prefix, max_tokens, Some(draft))?;
                // 再開でも読みを残す（応答が使えない場合の代わりに使う）。
                if let ServiceStep::Network(mut call) = step {
                    call.continuation["reading"] = json!(reading);
                    return Ok(ServiceStep::Network(call));
                }
                Ok(step)
            }
            (Some("generate"), Some("generate")) => {
                let prefix = continuation["prefix"].as_str().unwrap_or("");
                let generated = reply["text"].as_str().unwrap_or("");
                let best = format!("{prefix}{generated}");
                if best.is_empty() {
                    return Ok(fallback());
                }
                Ok(outputs(&best, None, draft))
            }
            _ => Ok(fallback()),
        }
    }
}

diy_ime2_nodes::export_service_guest!(ZenzaiConvert);

#[cfg(test)]
mod tests {
    use super::*;
    use diy_ime2_nodes::node::PrepareResources;

    struct NoResources;
    impl PrepareResources for NoResources {
        fn read(&mut self, _: &str, _: usize) -> Result<Arc<[u8]>, CoreError> {
            Err(CoreError::new("no-resource", "none"))
        }
    }

    fn inputs(reading: &str, draft: Option<&str>) -> Inputs {
        let mut inputs = Inputs::new();
        inputs.insert("reading".into(), text(reading));
        if let Some(draft) = draft {
            inputs.insert("draft".into(), text(draft));
        }
        inputs
    }

    fn context(resources: &mut NoResources) -> ServiceContext<'_> {
        ServiceContext {
            mode: None,
            resources,
        }
    }

    fn as_call(step: ServiceStep) -> (Value, Value) {
        let ServiceStep::Network(call) = step else {
            panic!("expected an inference call")
        };
        assert_eq!(call.binding, BINDING);
        (
            serde_json::from_slice(&call.body).unwrap(),
            call.continuation,
        )
    }

    fn out(step: ServiceStep) -> (String, usize) {
        let ServiceStep::Outputs(values) = step else {
            panic!("expected outputs")
        };
        let Some(OutputValue::Data(packet)) = values.get("out") else {
            panic!()
        };
        let Candidate::Text { text, .. } = &packet.root else {
            panic!()
        };
        let Some(OutputValue::Data(choices)) = values.get("candidates") else {
            panic!()
        };
        let Candidate::Choice { options } = &choices.root else {
            panic!()
        };
        (text.clone(), options.len())
    }

    fn reply(value: Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    /// The release producer packages `definition.json`; it must be what the module answers.
    #[test]
    fn packaged_definition_is_the_module_definition() {
        let packaged: Value = serde_json::from_str(include_str!("../definition.json")).unwrap();
        let actual = serde_json::to_value(ZenzaiConvert.definition()).unwrap();
        if std::env::var_os("ZENZAI_PRINT_DEFINITION").is_some() {
            println!("{}", serde_json::to_string_pretty(&actual).unwrap());
        }
        assert_eq!(packaged, actual);
    }

    #[test]
    fn prompt_uses_katakana_reading_and_bounded_left_context() {
        assert_eq!(to_katakana("きょうはa"), "キョウハa");
        let prompt = prompt("きょう は", &"文".repeat(50));
        assert!(prompt.starts_with('\u{EE02}'));
        assert_eq!(
            prompt.chars().filter(|c| *c == '文').count(),
            MAX_CONTEXT_CHARS
        );
        assert!(prompt.ends_with("\u{EE00}キョウ\u{3000}ハ\u{EE01}"));
    }

    #[test]
    fn a_matching_draft_is_kept_after_one_verify() {
        let node = ZenzaiConvert;
        let config = json!({"maxTokens":64});
        let mut resources = NoResources;
        let step = node
            .execute(
                &config,
                &inputs("きょうはいいてんきですね", Some("今日はいい天気ですね")),
                context(&mut resources),
            )
            .unwrap();
        let (request, continuation) = as_call(step);
        assert_eq!(request["method"], "verify");
        assert_eq!(request["candidate"], "今日はいい天気ですね");
        assert_eq!(
            request["prompt"],
            "\u{EE00}キョウハイイテンキデスネ\u{EE01}"
        );
        let response = reply(
            json!({"result":"verify","tokens":[{"piece":"今","logprob":-0.02,"matched":true}],"firstMismatch":null,"endLogprob":-0.001}),
        );
        let (best, count) = out(node
            .resume(&config, continuation, response, context(&mut resources))
            .unwrap());
        assert_eq!((best.as_str(), count), ("今日はいい天気ですね", 1));
    }

    #[test]
    fn a_mismatching_draft_is_corrected_from_the_first_difference() {
        let node = ZenzaiConvert;
        let config = json!({});
        let mut resources = NoResources;
        let (_, continuation) = as_call(
            node.execute(
                &config,
                &inputs("きょうはいいてんきですね", Some("京葉いい天気ですね")),
                context(&mut resources),
            )
            .unwrap(),
        );
        let verify = reply(json!({"result":"verify","tokens":[
            {"piece":"京","logprob":-7.0,"matched":false,"expected":"今"},
            {"piece":"葉","logprob":-7.7,"matched":false,"expected":"は"}],"firstMismatch":0,"endLogprob":-0.005}));
        let (request, continuation) = as_call(
            node.resume(&config, continuation, verify, context(&mut resources))
                .unwrap(),
        );
        assert_eq!(request["method"], "generate");
        assert_eq!(request["prefix"], "今");
        let generated =
            reply(json!({"result":"generate","text":"日はいい天気ですね","tokens":9,"ended":true}));
        let (best, count) = out(node
            .resume(&config, continuation, generated, context(&mut resources))
            .unwrap());
        assert_eq!(best, "今日はいい天気ですね");
        assert_eq!(count, 2, "model result plus the original draft");
    }

    #[test]
    fn without_a_draft_the_model_generates_and_errors_fall_back() {
        let node = ZenzaiConvert;
        let config = json!({"maxTokens":16});
        let mut resources = NoResources;
        let (request, continuation) = as_call(
            node.execute(&config, &inputs("かな", None), context(&mut resources))
                .unwrap(),
        );
        assert_eq!(request["method"], "generate");
        assert_eq!(request["maxTokens"], 16);
        let error = reply(json!({"result":"error","code":"inferenceFailed"}));
        let (best, _) = out(node
            .resume(&config, continuation, error, context(&mut resources))
            .unwrap());
        assert_eq!(best, "かな", "falls back to the reading");
        let (best, count) = out(node
            .execute(&config, &inputs("", None), context(&mut resources))
            .unwrap());
        assert_eq!((best.as_str(), count), ("", 1));
    }

    #[test]
    fn configuration_and_inputs_are_strict() {
        let node = ZenzaiConvert;
        assert!(node.validate_config(&json!({"maxTokens":64})).is_ok());
        for bad in [
            json!({"maxTokens":0}),
            json!({"maxTokens":257}),
            json!({"binding":"other"}),
            json!([]),
        ] {
            assert!(node.validate_config(&bad).is_err(), "{bad}");
        }
        let mut resources = NoResources;
        let long = "あ".repeat(MAX_READING_CHARS + 1);
        assert!(
            node.execute(&json!({}), &inputs(&long, None), context(&mut resources))
                .is_err()
        );
        assert_eq!(node.definition().kind, KIND);
    }
}
