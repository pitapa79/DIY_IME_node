//! 学習による候補の並べ替え `experimental.learning-rerank@1`（本体 #416）。
//!
//! 本体の「学習の照会」（`learn.lookup`）が返す「確定した回数」を使い、今の
//! 候補のうち確定したことのある表記を前へ出す。回数の多い順、同じ回数なら元の
//! 順。学習していない候補は元の順のまま後ろに続く。
//!
//! - 学習の情報がない（`learned` が未接続・NoOutput）ときは候補をそのまま返す。
//!   学習がオフでも、学習なしの順位を変えない。
//! - 照会の結果にあっても今の候補にない表記は足さない（別の用途の語を混ぜない）。
//! - 同じ表記が候補に2回以上あるときは、最初の1つだけを前へ出す（二重に効かせない）。
//!   照会の結果に同じ表記が2回あるときも、最初の回数だけを使う。
//! - 候補のどれかにスコアがあれば、前へ出した候補のスコアを「元の最大スコア＋回数」
//!   にして、スコアで選ぶ後段（候補選択）でも同じ順になるようにする。どの候補にも
//!   スコアがなければスコアは付けない。足して有限にならないときは元のスコアのまま。
//! - スコアの尺度は本体では決めない。この規則はこのノードの中だけのもの。
use std::{collections::HashMap, sync::Arc};

use serde_json::{Value, json};

use crate::{
    Candidate, ChoiceOption, Packet,
    node::{
        CoreError, InputPort, Inputs, Node, NodeDefinition, OutputValue, Outputs, Port,
        RootConstraint, RunContext,
    },
    tree::map_text,
};

pub const KIND: &str = "experimental.learning-rerank";
/// 照会の結果から読む表記の数の上限（本体の照会と同じ）。
const MAX_LEARNED: usize = 1024;

#[derive(Debug, Clone, Copy, Default)]
pub struct LearningRerank;

fn copy(option: &ChoiceOption, score: Option<f64>) -> ChoiceOption {
    ChoiceOption {
        value: map_text(&option.value, |text, meta| Candidate::Text {
            text: text.to_owned(),
            meta: meta.cloned(),
        }),
        score,
    }
}

fn choice<'a>(packet: &'a Packet, port: &str) -> Result<&'a [ChoiceOption], CoreError> {
    packet
        .validate()
        .map_err(|error| CoreError::new("invalid-packet", error.to_string()))?;
    match &packet.root {
        Candidate::Choice { options } => Ok(options),
        _ => Err(CoreError::new(
            "invalid-root",
            format!("{port}: expected Choice"),
        )),
    }
}

/// 表記ごとの確定回数。最初に出たものだけを使い、正の有限数でないものは無視する。
fn counts(learned: &[ChoiceOption]) -> HashMap<&str, f64> {
    let mut counts = HashMap::new();
    for option in learned.iter().take(MAX_LEARNED) {
        let Candidate::Text { text, .. } = &option.value else {
            continue;
        };
        if let Some(count) = option
            .score
            .filter(|count| count.is_finite() && *count > 0.0)
        {
            counts.entry(text.as_str()).or_insert(count);
        }
    }
    counts
}

/// 並べ替えた選択肢。学習の情報がなければ元の順・元のスコアのまま。
pub fn rerank(candidates: &[ChoiceOption], learned: Option<&[ChoiceOption]>) -> Vec<ChoiceOption> {
    let counts = learned.map(counts).unwrap_or_default();
    let mut promoted: Vec<(usize, f64)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, option) in candidates.iter().enumerate() {
        if let Candidate::Text { text, .. } = &option.value
            && let Some(&count) = counts.get(text.as_str())
            && seen.insert(text.as_str())
        {
            promoted.push((index, count));
        }
    }
    // 回数の多い順。同じ回数なら元の順（安定な並べ替え）。
    promoted.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top = candidates
        .iter()
        .filter_map(|option| option.score)
        .reduce(f64::max);
    let mut moved = vec![false; candidates.len()];
    let mut options = Vec::with_capacity(candidates.len());
    for &(index, count) in &promoted {
        moved[index] = true;
        let option = &candidates[index];
        let score = top
            .map(|top| top + count)
            .filter(|score| score.is_finite())
            .or(option.score);
        options.push(copy(option, score));
    }
    for (index, option) in candidates.iter().enumerate() {
        if !moved[index] {
            options.push(copy(option, option.score));
        }
    }
    options
}

/// ノードの定義（Registry 用と独立ゲスト用で共通）。
pub fn definition() -> NodeDefinition {
    let port = |id| {
        Port::packet(id)
            .with_language("ja")
            .with_root(RootConstraint::Choice)
    };
    let mut definition = NodeDefinition::new(
        KIND,
        1,
        vec![
            InputPort::required(port("candidates")),
            InputPort::optional(port("learned")),
        ],
        vec![port("out")],
    );
    definition.default_config = json!({});
    definition.config_schema =
        json!({"type": "object", "additionalProperties": false, "properties": {}});
    definition
}

/// 設定は空のオブジェクトだけ。
pub fn validate_config(config: &Value) -> Result<(), CoreError> {
    match config.as_object() {
        Some(object) if object.is_empty() => Ok(()),
        _ => Err(CoreError::new("invalid-config", "expected an empty object")),
    }
}

/// 入力から `out` を作る（Registry 用と独立ゲスト用で共通）。
pub fn execute(inputs: &Inputs, config: &Value) -> Result<Outputs, CoreError> {
    validate_config(config)?;
    let candidates = match inputs.get("candidates") {
        Some(OutputValue::Data(packet)) => choice(packet, "candidates")?,
        Some(OutputValue::NoOutput) => {
            return Ok([("out".into(), OutputValue::NoOutput)].into());
        }
        None => {
            return Err(CoreError::new(
                "missing-input",
                "required input: candidates",
            ));
        }
    };
    let learned = match inputs.get("learned") {
        Some(OutputValue::Data(packet)) => Some(choice(packet, "learned")?),
        Some(OutputValue::NoOutput) | None => None,
    };
    let options = rerank(candidates, learned);
    Ok([(
        "out".into(),
        OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options }))),
    )]
    .into())
}

impl Node for LearningRerank {
    fn definition(&self) -> NodeDefinition {
        definition()
    }

    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        validate_config(config)
    }

    fn execute(
        &self,
        _: RunContext<'_>,
        inputs: &Inputs,
        config: &Value,
    ) -> Result<Outputs, CoreError> {
        execute(inputs, config)
    }
}
