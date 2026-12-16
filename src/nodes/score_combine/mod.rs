//! 未採用の実験ノード。契約はexamples/nodes/score_combine/README.md。
use crate::{
    Candidate, ChoiceOption, Packet,
    node::{
        CoreError, InputPort, Inputs, Node, NodeDefinition, OutputValue, Outputs, Port,
        RootConstraint, RunContext,
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
pub const KIND: &str = "experimental.score-combine";
#[derive(Debug, Clone, Copy, Default)]
pub struct ScoreCombine;
#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Missing {
    Zero,
    Intersect,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    weight_a: f64,
    weight_b: f64,
    missing: Missing,
}
fn settings(config: &Value) -> Result<Settings, CoreError> {
    let object = config
        .as_object()
        .ok_or_else(|| CoreError::new("invalid-config", "expected an object"))?;
    const KEYS: &[&str] = &["weightA", "weightB", "missing"];
    if object.len() != KEYS.len() || KEYS.iter().any(|key| !object.contains_key(*key)) {
        return Err(CoreError::new(
            "invalid-config",
            "expected every declared setting and no unknown keys",
        ));
    }
    let settings: Settings = serde_json::from_value(config.clone())
        .map_err(|e| CoreError::new("invalid-config", e.to_string()))?;
    if !settings.weight_a.is_finite() || !settings.weight_b.is_finite() {
        return Err(CoreError::new(
            "invalid-config",
            "weights must be finite numbers",
        ));
    }
    Ok(settings)
}
/// 合計済みの候補の位置を値から引く索引。Text は同じ文字列の Text としか
/// 等しくならないので文字列で分け、それ以外の形は従来どおり全体比較する。
#[derive(Default)]
struct Positions<'a> {
    texts: BTreeMap<&'a str, Vec<usize>>,
    others: Vec<usize>,
}
impl<'a> Positions<'a> {
    fn find(&self, totals: &[(&Candidate, f64)], value: &Candidate) -> Option<usize> {
        let bucket = match value {
            Candidate::Text { text, .. } => {
                self.texts.get(text.as_str()).map_or(&[][..], Vec::as_slice)
            }
            _ => &self.others,
        };
        bucket
            .iter()
            .copied()
            .find(|&index| totals[index].0 == value)
    }
    fn insert(&mut self, value: &'a Candidate, index: usize) {
        match value {
            Candidate::Text { text, .. } => self.texts.entry(text).or_default().push(index),
            _ => self.others.push(index),
        }
    }
}
/// 候補（meta を含む完全な値）ごとに score を合計する。None は 0 として数える。
/// 並びは最初の出現順を保つ。
fn aggregate(options: &[ChoiceOption]) -> (Vec<(&Candidate, f64)>, Positions<'_>) {
    let mut totals: Vec<(&Candidate, f64)> = Vec::new();
    let mut positions = Positions::default();
    for option in options {
        let score = option.score.unwrap_or(0.0);
        if let Some(index) = positions.find(&totals, &option.value) {
            totals[index].1 += score;
        } else {
            positions.insert(&option.value, totals.len());
            totals.push((&option.value, score));
        }
    }
    (totals, positions)
}
fn combine(
    a: &[ChoiceOption],
    b: &[ChoiceOption],
    settings: &Settings,
) -> Result<Vec<ChoiceOption>, CoreError> {
    let (totals_a, positions_a) = aggregate(a);
    let (totals_b, positions_b) = aggregate(b);
    let mut combined: Vec<ChoiceOption> = Vec::new();
    for (value, sum_a) in &totals_a {
        let from_b = positions_b
            .find(&totals_b, value)
            .map(|index| totals_b[index].1);
        let total = match (settings.missing, from_b) {
            (Missing::Intersect, None) => continue,
            (_, from_b) => settings.weight_a * sum_a + settings.weight_b * from_b.unwrap_or(0.0),
        };
        if !total.is_finite() {
            return Err(CoreError::new(
                "non-finite-score",
                "combined score is not finite",
            ));
        }
        combined.push(ChoiceOption {
            value: (*value).clone(),
            score: Some(total),
        });
    }
    if matches!(settings.missing, Missing::Zero) {
        for (value, sum_b) in &totals_b {
            if positions_a.find(&totals_a, value).is_some() {
                continue;
            }
            let total = settings.weight_b * sum_b;
            if !total.is_finite() {
                return Err(CoreError::new(
                    "non-finite-score",
                    "combined score is not finite",
                ));
            }
            combined.push(ChoiceOption {
                value: (*value).clone(),
                score: Some(total),
            });
        }
    }
    Ok(combined)
}
impl Node for ScoreCombine {
    fn definition(&self) -> NodeDefinition {
        let port = |id| {
            Port::packet(id)
                .with_language("ja")
                .with_root(RootConstraint::Choice)
        };
        let mut definition = NodeDefinition::new(
            KIND,
            1,
            vec![
                InputPort::required(port("a")),
                InputPort::required(port("b")),
            ],
            vec![port("out")],
        );
        definition.default_config = json!({"weightA":1.0,"weightB":1.0,"missing":"zero"});
        definition.config_schema = json!({"type":"object","additionalProperties":false,"required":["weightA","weightB","missing"],"properties":{"weightA":{"type":"number"},"weightB":{"type":"number"},"missing":{"type":"string","enum":["zero","intersect"]}}});
        definition
    }
    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        settings(config).map(|_| ())
    }
    fn execute(
        &self,
        _: RunContext<'_>,
        inputs: &Inputs,
        config: &Value,
    ) -> Result<Outputs, CoreError> {
        let settings = settings(config)?;
        let a = inputs
            .get("a")
            .ok_or_else(|| CoreError::new("missing-input", "required input: a"))?;
        let b = inputs
            .get("b")
            .ok_or_else(|| CoreError::new("missing-input", "required input: b"))?;
        let (OutputValue::Data(packet_a), OutputValue::Data(packet_b)) = (a, b) else {
            return Ok([("out".into(), OutputValue::NoOutput)].into());
        };
        packet_a
            .validate()
            .map_err(|e| CoreError::new("invalid-packet", e.to_string()))?;
        packet_b
            .validate()
            .map_err(|e| CoreError::new("invalid-packet", e.to_string()))?;
        let Candidate::Choice { options: options_a } = &packet_a.root else {
            return Err(CoreError::new("invalid-root", "expected Choice"));
        };
        let Candidate::Choice { options: options_b } = &packet_b.root else {
            return Err(CoreError::new("invalid-root", "expected Choice"));
        };
        let options = combine(options_a, options_b, &settings)?;
        Ok([(
            "out".into(),
            OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options }))),
        )]
        .into())
    }
}
