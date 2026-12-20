//! 学習・手動の調整による候補の並べ替え `experimental.learning-rerank@1`（本体 #416・#419）。
//!
//! 本体の「学習の照会」（`learn.lookup`）が返す「確定した回数」と、「個人辞書の調整」
//! （`personal.adjust`）が返す「手動の重み」「出さない語」を使って、今の候補を並べ直す。
//! 優先は 抑制 ＞ 手動の重み ＞ 学習（本体 #482 §6 の 5）。
//!
//! - `suppressed` にある表記は、学習の回数や重みにかかわらず候補から外す。
//! - 残りは「重みの大きい順 → 回数の多い順 → 元の順」に並べる（安定な並べ替え）。
//!   重みも回数もない候補は元の順のまま。負の重みの候補は、重みのない候補より後ろへ。
//! - 学習・調整の情報がない（未接続・NoOutput）ときは候補をそのまま返す。
//! - 照会の結果にあっても今の候補にない表記は足さない（別の用途の語を混ぜない）。
//! - 同じ表記が候補に2回以上あるときは、最初の1つだけに回数と重みを効かせる（二重に効かせない）。
//!   照会の結果に同じ表記が2回あるときも、最初の値だけを使う。
//! - 候補のどれかにスコアがあれば、スコアで選ぶ後段（候補選択）でも同じ順になるように
//!   スコアを付け直す。重みがなければ、前へ出した候補を「元の最大スコア＋回数」にする（#416 と同じ）。
//!   重みがあれば、前に出た候補を「元の最大スコア＋（後ろからの順番）」、後ろへ回した候補を
//!   「元の最小スコア−（前からの順番）」にする。どの候補にもスコアがなければスコアは付けない。
//!   足して有限にならないときは元のスコアのまま。
//! - スコアの尺度は本体では決めない。この規則はこのノードの中だけのもの。
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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

/// 表記ごとの値。最初に出たものだけを使い、`keep` を満たさない値は無視する。
fn values(options: &[ChoiceOption], keep: impl Fn(f64) -> bool) -> HashMap<&str, f64> {
    let mut values = HashMap::new();
    for option in options.iter().take(MAX_LEARNED) {
        let Candidate::Text { text, .. } = &option.value else {
            continue;
        };
        if let Some(value) = option
            .score
            .filter(|value| value.is_finite() && keep(*value))
        {
            values.entry(text.as_str()).or_insert(value);
        }
    }
    values
}

/// 出さない表記。スコアは見ない。
fn hidden(suppressed: &[ChoiceOption]) -> HashSet<&str> {
    suppressed
        .iter()
        .take(MAX_LEARNED)
        .filter_map(|option| match &option.value {
            Candidate::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// 学習の回数・手動の調整。どれも省略できる。
#[derive(Debug, Clone, Copy, Default)]
pub struct Adjustments<'a> {
    pub learned: Option<&'a [ChoiceOption]>,
    pub weights: Option<&'a [ChoiceOption]>,
    pub suppressed: Option<&'a [ChoiceOption]>,
}

/// 学習の回数だけで並べ替える（#416 の形）。
pub fn rerank(candidates: &[ChoiceOption], learned: Option<&[ChoiceOption]>) -> Vec<ChoiceOption> {
    rerank_with(
        candidates,
        Adjustments {
            learned,
            ..Adjustments::default()
        },
    )
}

/// 並べ替えた選択肢。学習・調整の情報がなければ元の順・元のスコアのまま。
pub fn rerank_with(candidates: &[ChoiceOption], adjustments: Adjustments<'_>) -> Vec<ChoiceOption> {
    let counts = adjustments
        .learned
        .map(|learned| values(learned, |count| count > 0.0))
        .unwrap_or_default();
    let weights = adjustments
        .weights
        .map(|weights| values(weights, |weight| weight != 0.0))
        .unwrap_or_default();
    let hidden = adjustments.suppressed.map(hidden).unwrap_or_default();
    // (元の位置, 重み, 回数)。同じ表記の2つ目以降は 0, 0。
    let mut seen = HashSet::new();
    let mut rows: Vec<(usize, f64, f64)> = Vec::with_capacity(candidates.len());
    for (index, option) in candidates.iter().enumerate() {
        let text = match &option.value {
            Candidate::Text { text, .. } => Some(text.as_str()),
            _ => None,
        };
        if text.is_some_and(|text| hidden.contains(text)) {
            continue;
        }
        let (weight, count) = match text {
            Some(text) if seen.insert(text) => (
                weights.get(text).copied().unwrap_or(0.0),
                counts.get(text).copied().unwrap_or(0.0),
            ),
            _ => (0.0, 0.0),
        };
        rows.push((index, weight, count));
    }
    // 重みの大きい順 → 回数の多い順。同じなら元の順（安定な並べ替え）。
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.total_cmp(&a.2)));
    let scores: Vec<f64> = candidates
        .iter()
        .filter_map(|option| option.score)
        .collect();
    let top = scores.iter().copied().reduce(f64::max);
    let bottom = scores.iter().copied().reduce(f64::min);
    let weighted = rows.iter().any(|row| row.1 != 0.0);
    let promoted = |weight: f64, count: f64| weight > 0.0 || (weight == 0.0 && count > 0.0);
    let ahead = rows.iter().filter(|row| promoted(row.1, row.2)).count();
    let mut behind = 0usize;
    rows.iter()
        .enumerate()
        .map(|(position, &(index, weight, count))| {
            let option = &candidates[index];
            let score = if promoted(weight, count) {
                let bonus = if weighted {
                    (ahead - position) as f64
                } else {
                    count
                };
                top.map(|top| top + bonus)
            } else if weight < 0.0 {
                behind += 1;
                bottom.map(|bottom| bottom - behind as f64)
            } else {
                None
            };
            copy(
                option,
                score.filter(|score| score.is_finite()).or(option.score),
            )
        })
        .collect()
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
            InputPort::optional(port("weights")),
            InputPort::optional(port("suppressed")),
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
    let optional = |port: &str| match inputs.get(port) {
        Some(OutputValue::Data(packet)) => choice(packet, port).map(Some),
        Some(OutputValue::NoOutput) | None => Ok(None),
    };
    let options = rerank_with(
        candidates,
        Adjustments {
            learned: optional("learned")?,
            weights: optional("weights")?,
            suppressed: optional("suppressed")?,
        },
    );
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
