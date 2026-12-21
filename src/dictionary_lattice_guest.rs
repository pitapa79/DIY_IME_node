//! 格子探索ノードの companion guest（準備と実行）。既定の Node 一覧には入れない。
//! 準備：Host が渡した各ファイルを範囲読取で少しずつ読み、索引を書き出す。
//! 実行：準備済み索引を範囲読取で引き、候補を Choice で返す。
use crate::{
    Candidate, ChoiceOption, Packet,
    dictionary_lattice::{self as lattice, Bytes, config},
    guest::{self, WireValue},
    node::{CoreError, InputPort, NodeDefinition, OutputValue, Port, RootConstraint},
};
use diy_ime2_wasm_resource_sdk::{MAX_CHUNK_BYTES, Operation, Request, Resource};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

pub fn definition() -> NodeDefinition {
    let mut definition = NodeDefinition::new(
        config::KIND,
        1,
        vec![InputPort::required(
            Port::packet("in")
                .with_language("ja")
                .with_root(RootConstraint::Text),
        )],
        vec![
            Port::packet("out")
                .with_language("ja")
                .with_root(RootConstraint::Choice),
        ],
    );
    definition.default_config = json!({"sources":[]});
    definition.config_schema = json!({"type":"object","required":["sources"],"additionalProperties":false,
        "properties":{"sources":{"type":"array","minItems":0,"maxItems":lattice::MAX_SOURCES},
        "model":{"type":"string"},"max":{"type":"integer","minimum":1,"maximum":lattice::MAX_CANDIDATES}}});
    definition
}

/// 範囲読取で読む資源。1回の読取は SDK の上限以下に分ける。
struct Ranged(Resource);
impl Bytes for Ranged {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read(&self, offset: u64, len: usize) -> Result<Cow<'_, [u8]>, CoreError> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let count = (len - out.len()).min(MAX_CHUNK_BYTES);
            let part = self
                .0
                .read_exact(offset + out.len() as u64, count)
                .map_err(|_| CoreError::new("lattice-source", "range read failed"))?;
            out.extend(part);
        }
        Ok(Cow::Owned(out))
    }
}

fn decode(bytes: &[u8]) -> Result<Request<Value, BTreeMap<String, WireValue>>, CoreError> {
    if bytes.len() > guest::MAX_MESSAGE_BYTES {
        return Err(CoreError::new("guest-limit", "guest message exceeds limit"));
    }
    let request: Request<Value, BTreeMap<String, WireValue>> = serde_json::from_slice(bytes)
        .map_err(|_| CoreError::new("guest-json", "invalid resource guest request"))?;
    request
        .validate()
        .map_err(|_| CoreError::new("guest-json", "invalid resource guest descriptor"))?;
    if request.node.kind != config::KIND || request.node.version != 1 {
        return Err(CoreError::new(
            "unknown-kind",
            "resource guest Node kind/version is not registered",
        ));
    }
    Ok(request)
}
fn reply(result: Result<Value, CoreError>) -> Vec<u8> {
    let value = match result {
        Ok(data) => json!({"apiVersion":1,"ok":true,"data":data}),
        Err(error) => json!({"apiVersion":1,"ok":false,"error":error}),
    };
    match serde_json::to_vec(&value) {
        Ok(bytes) if bytes.len() <= guest::MAX_MESSAGE_BYTES => bytes,
        _ => serde_json::to_vec(&json!({"apiVersion":1,"ok":false,"error":{"code":"guest-limit","message":"guest response exceeds limit"}})).unwrap(),
    }
}

#[cfg(feature = "dictionary-lattice-producer")]
pub fn handle_prepare(bytes: &[u8]) -> Vec<u8> {
    use diy_ime2_wasm_resource_sdk::{ArtifactWriter, PreparationAcknowledgement};
    let result = (|| {
        let request = decode(bytes)?;
        let Operation::PrepareArtifact {
            config: value,
            resources,
        } = request.operation
        else {
            return Err(CoreError::new(
                "guest-operation",
                "expected prepareArtifact",
            ));
        };
        let config = config::parse(&value)?;
        if resources.0.len() != config.sources.len() {
            return Err(CoreError::new(
                "lattice-source",
                "Host supplied a different set of files",
            ));
        }
        let mut ranged = Vec::new();
        for source in &config.sources {
            let descriptor = resources.0.get(&source.path).ok_or_else(|| {
                CoreError::new("lattice-source", "snapshot was not supplied by Host")
            })?;
            let resource = Resource::try_from(*descriptor)
                .map_err(|_| CoreError::new("lattice-source", "invalid original descriptor"))?;
            ranged.push(Ranged(resource));
        }
        let sources: Vec<_> = config
            .sources
            .iter()
            .zip(&ranged)
            .map(|(s, bytes)| lattice::Source {
                role: s.role.clone(),
                bytes,
            })
            .collect();
        let mut writer = std::io::BufWriter::with_capacity(MAX_CHUNK_BYTES, ArtifactWriter::new());
        lattice::build(&sources, config.model.as_deref(), &mut writer)?;
        let writer = writer
            .into_inner()
            .map_err(|_| CoreError::new("lattice-output", "artifact delivery failed"))?;
        let acknowledgement = PreparationAcknowledgement::new(
            lattice::FORMAT.into(),
            lattice::VERSION,
            writer.bytes_written(),
        )
        .map_err(|_| CoreError::new("lattice-output", "artifact acknowledgement failed"))?;
        serde_json::to_value(acknowledgement)
            .map_err(|_| CoreError::new("guest-json", "artifact acknowledgement encoding failed"))
    })();
    reply(result)
}

/// 導入時に Host が送る問い合わせ（自己紹介と設定の検査）。読取は伴わない。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inquiry {
    api_version: u32,
    node: diy_ime2_wasm_resource_sdk::NodeIdentity,
    operation: Question,
}
#[derive(serde::Deserialize)]
#[serde(tag = "method", rename_all = "camelCase", deny_unknown_fields)]
enum Question {
    Describe,
    Validate {
        config: Value,
    },
    /// 索引を作らない経路。ファイル全体を毎回渡す方式には対応しない。
    Prepare {
        #[serde(rename = "config")]
        _config: Value,
        #[serde(rename = "resources")]
        _resources: Value,
    },
    Execute {
        #[serde(rename = "config")]
        _config: Value,
        #[serde(rename = "inputs")]
        _inputs: Value,
    },
}
fn answer(inquiry: Inquiry) -> Result<Value, CoreError> {
    if inquiry.api_version != 1 {
        return Err(CoreError::new("guest-api", "unsupported guest API version"));
    }
    if inquiry.node.kind != config::KIND || inquiry.node.version != 1 {
        return Err(CoreError::new(
            "unknown-kind",
            "resource guest Node kind/version is not registered",
        ));
    }
    match inquiry.operation {
        Question::Describe => serde_json::to_value(definition())
            .map_err(|_| CoreError::new("guest-json", "definition encoding failed")),
        Question::Validate { config } => {
            config::validate(&config)?;
            Ok(json!({"valid":true}))
        }
        Question::Prepare { .. } | Question::Execute { .. } => Err(CoreError::new(
            "lattice-not-prepared",
            "connect a dictionary set with roles to the dictionary input",
        )),
    }
}

/// パッケージに入る Wasm。範囲読取を import しないので、読取の許可がない
/// 導入時の検査でもそのまま動く。準備と検索は別の固定済み Wasm が行う。
pub fn handle_package(bytes: &[u8]) -> Vec<u8> {
    if bytes.len() > guest::MAX_MESSAGE_BYTES {
        return reply(Err(CoreError::new(
            "guest-limit",
            "guest message exceeds limit",
        )));
    }
    reply(
        serde_json::from_slice::<Inquiry>(bytes)
            .map_err(|_| CoreError::new("guest-json", "invalid guest request"))
            .and_then(answer),
    )
}

pub fn handle_execute(bytes: &[u8]) -> Vec<u8> {
    let result = (|| {
        let request = decode(bytes)?;
        let Operation::ExecutePrepared {
            config: value,
            artifact: descriptor,
            inputs,
            mode: _,
        } = request.operation
        else {
            return Err(CoreError::new(
                "guest-operation",
                "expected executePrepared",
            ));
        };
        let config = config::parse(&value)?;
        if descriptor.format != lattice::FORMAT || descriptor.version != lattice::VERSION {
            return Err(CoreError::new(
                "lattice-not-prepared",
                "unsupported lattice index format",
            ));
        }
        let definition = definition();
        let inputs = guest::artifact_inputs(&definition, inputs)?;
        let input = inputs
            .get("in")
            .ok_or_else(|| CoreError::new("missing-input", "required input in is missing"))?;
        let OutputValue::Data(packet) = input else {
            return guest::artifact_outputs(
                &definition,
                [("out".into(), OutputValue::NoOutput)].into(),
            );
        };
        packet
            .validate()
            .map_err(|error| CoreError::new("invalid-packet", error.to_string()))?;
        let Candidate::Text { text, .. } = &packet.root else {
            return Err(CoreError::new(
                "invalid-root",
                "lattice lookup requires Text",
            ));
        };
        let resource = Resource::try_from(descriptor.resource)
            .map_err(|_| CoreError::new("lattice-not-prepared", "invalid artifact descriptor"))?;
        let ranged = Ranged(resource);
        let cache = lattice::WindowCache::new(&ranged, 4096, 4 * 1024 * 1024);
        let index = lattice::Index::open(&cache)?;
        let options = lattice::convert(&index, text, config.max)?
            .into_iter()
            .map(|candidate| ChoiceOption {
                value: Candidate::Text {
                    text: candidate.text,
                    meta: None,
                },
                score: Some(-(candidate.cost as f64)),
            })
            .collect();
        let output = OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options })));
        guest::artifact_outputs(&definition, [("out".into(), output)].into())
    })();
    reply(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_rejects_unknown_roles_keys_and_duplicates() {
        let ok = json!({"sources":[{"path":"a.txt","role":"words"},{"path":"c.txt","role":"connection"},
            {"path":"id.def","role":"posNames"},{"path":"l.tsv","role":"list","bonus":100}],"max":4});
        let parsed = config::parse(&ok).unwrap();
        assert_eq!(parsed.sources.len(), 4);
        assert_eq!(parsed.max, 4);
        for bad in [
            json!({"sources":[]}),
            json!({"sources":[{"path":"a","role":"other"}]}),
            json!({"sources":[{"path":"a","role":"words","bonus":1}]}),
            json!({"sources":[{"path":"a","role":"words"},{"path":"a","role":"connection"}]}),
            json!({"sources":[{"path":"a","role":"words"}],"max":17}),
            json!({"sources":[{"path":"a","role":"words"}],"model":"x"}),
            json!({"sources":[{"path":"a","role":"words"}],"extra":1}),
        ] {
            assert_eq!(
                config::parse(&bad).unwrap_err().code,
                "invalid-config",
                "{bad}"
            );
        }
    }
    #[test]
    fn package_module_describes_itself_and_checks_settings() {
        let ask = |kind: &str, operation: Value| -> Value {
            let request =
                json!({"apiVersion":1,"node":{"kind":kind,"version":1},"operation":operation});
            serde_json::from_slice(&handle_package(&serde_json::to_vec(&request).unwrap())).unwrap()
        };
        let described = ask(config::KIND, json!({"method":"describe"}));
        assert_eq!(
            described["data"],
            serde_json::to_value(definition()).unwrap()
        );
        assert_eq!(
            described["data"],
            serde_json::from_str::<Value>(include_str!(
                "../wasm/dictionary-lattice/definition.json"
            ))
            .unwrap()
        );
        let refused = ask("text.other", json!({"method":"describe"}));
        assert_eq!(refused["error"]["code"], "unknown-kind");
        let check = |config: Value| ask(config::KIND, json!({"method":"validate","config":config}));
        assert_eq!(check(definition().default_config)["data"]["valid"], true);
        assert_eq!(
            check(json!({"sources":[{"path":"a","role":"words"}]}))["data"]["valid"],
            true
        );
        assert_eq!(
            check(json!({"sources":[],"max":4}))["error"]["code"],
            "invalid-config"
        );
        // Without a prepared index there is nothing to search.
        let run = ask(
            config::KIND,
            json!({"method":"execute","config":{"sources":[]},"inputs":{}}),
        );
        assert_eq!(run["error"]["code"], "lattice-not-prepared", "{run}");
        let prepare = ask(
            config::KIND,
            json!({"method":"prepare","config":{"sources":[]},"resources":{}}),
        );
        assert_eq!(prepare["error"]["code"], "lattice-not-prepared");
    }
    #[test]
    fn execute_validates_identity_and_format_before_reading() {
        let request = |kind: &str, format: &str| {
            json!({"apiVersion":1,"node":{"kind":kind,"version":1},
                "operation":{"method":"executePrepared","config":{"sources":[{"path":"a","role":"words"}]},
                "artifact":{"resource":{"id":1,"length":80},"format":format,"version":1},
                "inputs":{"in":{"state":"noOutput"}}}})
        };
        let code = |value: Value| {
            let reply: Value =
                serde_json::from_slice(&handle_execute(&serde_json::to_vec(&value).unwrap()))
                    .unwrap();
            reply["error"]["code"].as_str().unwrap_or("").to_owned()
        };
        assert_eq!(code(request("other", lattice::FORMAT)), "unknown-kind");
        assert_eq!(code(request(config::KIND, "wrong")), "lattice-not-prepared");
        let reply: Value = serde_json::from_slice(&handle_execute(
            &serde_json::to_vec(&request(config::KIND, lattice::FORMAT)).unwrap(),
        ))
        .unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["data"]["out"]["state"], "noOutput");
    }
}
