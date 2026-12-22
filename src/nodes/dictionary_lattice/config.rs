//! 格子探索ノードの設定（`text.dictionary-lattice@1`）。Host が集合の枠から
//! 導出した `sources` を受け取る。パスは明示 Host ルート基準の相対名。
use super::{BiasScale, ListDecl, MAX_CANDIDATES, MAX_SOURCES, Role};
use crate::CoreError;
use serde_json::Value;

pub const KIND: &str = "text.dictionary-lattice";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceConfig {
    pub path: String,
    pub role: Role,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub sources: Vec<SourceConfig>,
    /// 接続モデルの識別子（`mozc-connection:<sha256>:<n>`）。あれば作成時に照合する。
    pub model: Option<String>,
    pub max: usize,
    /// 探索中の補正を費用に直す規則（本体 #425）。
    pub scale: BiasScale,
}

fn invalid(message: &str) -> CoreError {
    CoreError::new("invalid-config", message)
}
fn path(value: &Value) -> Result<String, CoreError> {
    value
        .as_str()
        .filter(|p| !p.is_empty() && p.len() <= 4096 && !p.contains('\0'))
        .map(str::to_owned)
        .ok_or_else(|| invalid("path must be a nonempty resource name up to 4096 UTF-8 bytes"))
}
fn small(value: Option<&Value>, default: u16, name: &str) -> Result<u16, CoreError> {
    match value {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n <= 10_000)
            .ok_or_else(|| invalid(&format!("{name} must be an integer from 0 to 10000"))),
    }
}

/// 設定の検査。Host が集合から導出する前の既定値（空の `sources`）だけは、
/// まだ配線していない状態として認める。準備と実行は `parse` で拒否する。
pub fn validate(config: &Value) -> Result<(), CoreError> {
    if *config == serde_json::json!({"sources":[]}) {
        return Ok(());
    }
    parse(config).map(drop)
}

pub fn parse(config: &Value) -> Result<Config, CoreError> {
    let object = config
        .as_object()
        .ok_or_else(|| invalid("expected an object"))?;
    if object.keys().any(|k| {
        !matches!(
            k.as_str(),
            "sources"
                | "model"
                | "max"
                | "countBonus"
                | "maxCountBonus"
                | "weightBonus"
                | "phrases"
                | "partialPhrases"
        )
    }) {
        return Err(invalid("unknown configuration key"));
    }
    let items = object
        .get("sources")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty() && a.len() <= MAX_SOURCES)
        .ok_or_else(|| invalid("sources must list 1 to 16 files"))?;
    let mut sources = Vec::new();
    for item in items {
        let item = item
            .as_object()
            .ok_or_else(|| invalid("each source must be an object"))?;
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        let allowed: &[&str] = if role == "list" {
            &["path", "role", "pos", "bonus", "perWeight"]
        } else {
            &["path", "role"]
        };
        if item.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err(invalid("unknown source key"));
        }
        let role = match role {
            "words" => Role::Words,
            "connection" => Role::Connection,
            "posNames" => Role::PosNames,
            "list" => {
                let default = ListDecl::default();
                Role::List(ListDecl {
                    pos: match item.get("pos") {
                        None => default.pos,
                        Some(v) => v
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 256)
                            .ok_or_else(|| invalid("pos must be a pos name"))?
                            .into(),
                    },
                    bonus: small(item.get("bonus"), default.bonus, "bonus")?,
                    per_weight: small(item.get("perWeight"), default.per_weight, "perWeight")?,
                })
            }
            _ => return Err(invalid("role must be words, connection, posNames or list")),
        };
        let path = path(item.get("path").unwrap_or(&Value::Null))?;
        if sources.iter().any(|s: &SourceConfig| s.path == path) {
            return Err(invalid("a file is listed twice"));
        }
        sources.push(SourceConfig { path, role });
    }
    let model = match object.get("model") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|s| s.starts_with("mozc-connection:") && s.len() <= 128)
                .ok_or_else(|| invalid("model must be a mozc-connection identifier"))?
                .to_owned(),
        ),
    };
    let max = match object.get("max") {
        None => 8,
        Some(v) => v
            .as_u64()
            .map(|n| n as usize)
            .filter(|n| (1..=MAX_CANDIDATES).contains(n))
            .ok_or_else(|| invalid("max must be 1 to 16"))?,
    };
    let number = |name: &str, default: u32, most: u32| match object.get(name) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= u64::from(most))
            .map(|n| n as u32)
            .ok_or_else(|| invalid(&format!("{name} must be an integer from 0 to {most}"))),
    };
    let flag = |name: &str, default: bool| match object.get(name) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| invalid(&format!("{name} must be true or false"))),
    };
    let default = BiasScale::default();
    let scale = BiasScale {
        per_count: number("countBonus", default.per_count, 10_000)?,
        max_count: number("maxCountBonus", default.max_count, 100_000)?,
        per_weight: number("weightBonus", default.per_weight, 100)?,
        phrases: flag("phrases", default.phrases)?,
        partial_phrases: flag("partialPhrases", default.partial_phrases)?,
    };
    Ok(Config {
        sources,
        model,
        max,
        scale,
    })
}
