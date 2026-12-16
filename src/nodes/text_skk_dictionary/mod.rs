//! 未採用の実験ノード。SKK形式辞書の完全一致検索。契約はexamples/nodes/text_skk_dictionary/README.md。
use std::{
    collections::BTreeMap,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    Candidate, ChoiceOption, Packet,
    node::{
        CoreError, InputPort, Node, NodeDefinition, OutputValue, Outputs, Port, PrepareResources,
        PreparedNode, RootConstraint, RunContext,
    },
};

use crate::nodes::dictionary_exact::{MAX_CODE_POINTS, MAX_FILE_BYTES};

pub const KIND: &str = "experimental.text-skk-dictionary";
pub const MAX_LIMIT: usize = 1024;
pub const DEFAULT_LIMIT: usize = 64;

#[derive(Debug)]
pub struct SkkDictionary {
    /// 全件検証を通過した辞書の本文。
    text: String,
    /// 見出し語 → 候補（ファイル順、注釈なし）。
    /// Wasm Guestは実行ごとに辞書を組み立てて1回だけ引くため、1回目の検索は
    /// 本文の走査で済ませ、同じ辞書を2回目に引いたときに初めて作る。
    entries: OnceLock<BTreeMap<String, Vec<String>>>,
    searched: AtomicBool,
}

impl Clone for SkkDictionary {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            entries: self.entries.clone(),
            searched: AtomicBool::new(self.searched.load(Ordering::Relaxed)),
        }
    }
}

/// 見出し語と候補が同じなら、注釈や空行の違いがあっても等しい。
impl PartialEq for SkkDictionary {
    fn eq(&self, other: &Self) -> bool {
        self.entries() == other.entries()
    }
}

/// 検証済みの本文の各見出し行について、見出し語と `/` で囲まれた中身を渡す。
/// 形式の誤りは最初の誤った行で返す。
fn scan_lines<'a>(text: &'a str, mut row: impl FnMut(&'a str, &'a str)) -> Result<(), CoreError> {
    for (index, raw_line) in text.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let malformed = || {
            CoreError::new(
                "dictionary-format",
                format!("malformed SKK entry at line {}", index + 1),
            )
        };
        let (heading, rest) = line.split_once(' ').ok_or_else(malformed)?;
        let inner = rest
            .strip_prefix('/')
            .and_then(|rest| rest.strip_suffix('/'))
            .ok_or_else(malformed)?;
        if heading.is_empty() || inner.is_empty() || candidates(inner).any(str::is_empty) {
            return Err(malformed());
        }
        row(heading, inner);
    }
    Ok(())
}

/// `/` で区切られた候補から注釈（;以降）を取り除く。
fn candidates(inner: &str) -> impl Iterator<Item = &str> {
    inner
        .split('/')
        .map(|part| part.split(';').next().unwrap_or(""))
}

impl SkkDictionary {
    /// SKK形式（UTF-8）を全件検証して不変の辞書にする。
    /// 見出し語は完全一致のみ。候補はファイル順で、注釈（;以降）は取り除く。
    pub fn from_skk_bytes(bytes: &[u8]) -> Result<Self, CoreError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(CoreError::new(
                "dictionary-limit",
                "SKK dictionary exceeds the file byte limit",
            ));
        }
        let text = std::str::from_utf8(bytes).map_err(|error| {
            CoreError::new(
                "dictionary-read",
                format!("dictionary is not UTF-8: {error}"),
            )
        })?;
        scan_lines(text, |_, _| ())?;
        Ok(Self {
            text: text.to_owned(),
            entries: OnceLock::new(),
            searched: AtomicBool::new(false),
        })
    }

    fn entries(&self) -> &BTreeMap<String, Vec<String>> {
        self.entries.get_or_init(|| {
            let mut entries: BTreeMap<String, Vec<String>> = BTreeMap::new();
            // 検証済みの本文なので誤りは起きない。
            let _ = scan_lines(&self.text, |heading, inner| {
                entries
                    .entry(heading.to_owned())
                    .or_default()
                    .extend(candidates(inner).map(str::to_owned));
            });
            entries
        })
    }

    /// 見出し語が `text` の候補をファイル順で、最大limit件返す。
    fn matching(&self, text: &str, limit: usize) -> Vec<&str> {
        if self.entries.get().is_none() && !self.searched.swap(true, Ordering::Relaxed) {
            let mut found: Vec<&str> = Vec::new();
            // 検証済みの本文なので誤りは起きない。
            let _ = scan_lines(&self.text, |heading, inner| {
                if heading == text && found.len() < limit {
                    found.extend(candidates(inner).take(limit - found.len()));
                }
            });
            return found;
        }
        self.entries()
            .get(text)
            .into_iter()
            .flatten()
            .take(limit)
            .map(String::as_str)
            .collect()
    }

    pub fn lookup_packet(&self, input: &Packet, limit: usize) -> Result<Packet, CoreError> {
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(CoreError::new(
                "invalid-config",
                "limit must be an integer between 1 and 1024",
            ));
        }
        input
            .validate()
            .map_err(|error| CoreError::new("invalid-packet", error.to_string()))?;
        let Candidate::Text { text, .. } = &input.root else {
            return Err(CoreError::new("invalid-root", "SKK lookup requires Text"));
        };
        if text.chars().count() > MAX_CODE_POINTS {
            return Err(CoreError::new(
                "dictionary-input-limit",
                "input exceeds 4096 code points",
            ));
        }
        let mut options: Vec<ChoiceOption> = Vec::new();
        if !text.is_empty() {
            for candidate in self.matching(text, limit) {
                options.push(ChoiceOption {
                    value: Candidate::Text {
                        text: candidate.to_owned(),
                        meta: None,
                    },
                    score: None,
                });
            }
        }
        Ok(Packet::new(Candidate::Choice { options }))
    }

    pub fn lookup_output(
        &self,
        input: &OutputValue,
        limit: usize,
    ) -> Result<OutputValue, CoreError> {
        match input {
            OutputValue::Data(packet) => self
                .lookup_packet(packet, limit)
                .map(|packet| OutputValue::Data(Arc::new(packet))),
            OutputValue::NoOutput => Ok(OutputValue::NoOutput),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TextSkkDictionary;
struct PreparedTextSkkDictionary {
    dictionary: SkkDictionary,
    limit: usize,
}

fn config_parts(config: &serde_json::Value) -> Result<(&str, usize), CoreError> {
    let object = config
        .as_object()
        .ok_or_else(|| CoreError::new("invalid-config", "expected an object"))?;
    if object.len() != 2 || !object.contains_key("path") || !object.contains_key("limit") {
        return Err(CoreError::new(
            "invalid-config",
            "expected only path and limit",
        ));
    }
    let path = object["path"]
        .as_str()
        .filter(|path| !path.is_empty() && path.len() <= 4096 && !path.contains('\0'))
        .ok_or_else(|| {
            CoreError::new(
                "invalid-config",
                "path must be a nonempty resource name up to 4096 UTF-8 bytes",
            )
        })?;
    let limit = object["limit"]
        .as_u64()
        .filter(|limit| (1..=MAX_LIMIT as u64).contains(limit))
        .ok_or_else(|| {
            CoreError::new(
                "invalid-config",
                "limit must be an integer between 1 and 1024",
            )
        })? as usize;
    Ok((path, limit))
}

impl Node for TextSkkDictionary {
    fn definition(&self) -> NodeDefinition {
        let mut definition = NodeDefinition::new(
            KIND,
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
        definition.default_config = serde_json::json!({"path":"dictionary.skk","limit":64});
        definition.config_schema = serde_json::json!({"type":"object","required":["path","limit"],"additionalProperties":false,"properties":{"path":{"type":"string","minLength":1,"description":"明示Hostルート基準の相対名。区切りは /"},"limit":{"type":"integer","minimum":1,"maximum":1024}}});
        definition
    }
    fn validate_config(&self, config: &serde_json::Value) -> Result<(), CoreError> {
        config_parts(config).map(|_| ())
    }
    fn prepare(
        &self,
        config: &serde_json::Value,
        resources: &mut dyn PrepareResources,
    ) -> Result<Option<Arc<dyn PreparedNode>>, CoreError> {
        let (path, limit) = config_parts(config)?;
        let bytes = resources.read(path, MAX_FILE_BYTES).map_err(|error| {
            let code = match error.code.as_str() {
                "resource-unavailable" | "resource-path" => "dictionary-path",
                "resource-limit" => "dictionary-limit",
                "resource-read" | "resource-busy" | "resource-deadline" | "resource-platform" => {
                    "dictionary-read"
                }
                _ => &error.code,
            };
            CoreError::new(code, error.message)
        })?;
        let dictionary = SkkDictionary::from_skk_bytes(&bytes)?;
        Ok(Some(Arc::new(PreparedTextSkkDictionary {
            dictionary,
            limit,
        })))
    }
    fn execute(
        &self,
        _: RunContext<'_>,
        _: &crate::node::Inputs,
        config: &serde_json::Value,
    ) -> Result<Outputs, CoreError> {
        config_parts(config)?;
        Err(CoreError::new(
            "dictionary-not-prepared",
            "prepare the dictionary with explicit Host resources before execution",
        ))
    }
}
impl PreparedNode for PreparedTextSkkDictionary {
    fn execute(
        &self,
        _: RunContext<'_>,
        inputs: &crate::node::Inputs,
    ) -> Result<Outputs, CoreError> {
        let input = inputs
            .get("in")
            .ok_or_else(|| CoreError::new("missing-input", "required input in was not provided"))?;
        Ok([(
            "out".into(),
            self.dictionary.lookup_output(input, self.limit)?,
        )]
        .into())
    }
}
