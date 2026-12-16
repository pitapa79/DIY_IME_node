//! 未採用の実験ノード。あいまい検索辞書検索。契約はexamples/nodes/dictionary_fuzzy/README.md。
//!
//! prepareで明示Host資源を取得し、text.dictionary-exactと同じ全件検証を通過した
//! 不変の辞書を所有する。索引成果物v1は読みのハッシュ順でありあいまい検索の範囲を
//! 取り出せないため再利用しない。完全一致とは別責務であり、一致なし・空入力では
//! 原文を候補として返さず、空のChoiceを返す。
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

use crate::nodes::dictionary_exact::{Entry, MAX_CODE_POINTS, MAX_FILE_BYTES, collect_entries};

pub const KIND: &str = "experimental.text-dictionary-fuzzy";
pub const MAX_LIMIT: usize = 1024;
pub const DEFAULT_LIMIT: usize = 64;
pub const MAX_DISTANCE: usize = 3;
pub const DEFAULT_MAX_DISTANCE: usize = 1;

#[derive(Debug)]
pub struct FuzzyDictionary {
    /// 読みの昇順。
    readings: Vec<(String, Vec<Entry>)>,
    /// Wasm Guestは実行ごとに辞書を組み立てて1回だけ引くため、1回目の検索は
    /// 全件走査で済ませ、同じ辞書を2回目に引いたときに初めて索引を作る。
    index: OnceLock<FuzzyIndex>,
    searched: AtomicBool,
}

#[derive(Debug, Clone)]
struct FuzzyIndex {
    /// 読みのコードポイント列。検索ごとに分解しない。
    chars: Vec<Vec<char>>,
    /// 読みごとの文字集合の要約（`char_mask`）。
    masks: Vec<u64>,
    /// 読みのコードポイント数 → `readings` の添字（昇順）。
    /// 長さの差がmax_distanceを超える読みは距離を計算せずに除く。
    by_length: BTreeMap<usize, Vec<usize>>,
}

impl Clone for FuzzyDictionary {
    fn clone(&self) -> Self {
        Self {
            readings: self.readings.clone(),
            index: self.index.clone(),
            searched: AtomicBool::new(self.searched.load(Ordering::Relaxed)),
        }
    }
}

/// 索引は検索結果を変えないため、辞書の内容だけを比べる。
impl PartialEq for FuzzyDictionary {
    fn eq(&self, other: &Self) -> bool {
        self.readings == other.readings
    }
}

impl FuzzyDictionary {
    /// text.dictionary-exactと同じ全件検証を通過した場合だけ辞書を返す。
    pub fn from_tsv_bytes(bytes: &[u8]) -> Result<Self, CoreError> {
        Ok(Self {
            readings: collect_entries(bytes)?.into_iter().collect(),
            index: OnceLock::new(),
            searched: AtomicBool::new(false),
        })
    }

    fn build_index(&self) -> FuzzyIndex {
        let chars: Vec<Vec<char>> = self
            .readings
            .iter()
            .map(|(reading, _)| reading.chars().collect())
            .collect();
        let masks = chars.iter().map(|chars| char_mask(chars)).collect();
        let mut by_length: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, chars) in chars.iter().enumerate() {
            by_length.entry(chars.len()).or_default().push(index);
        }
        FuzzyIndex {
            chars,
            masks,
            by_length,
        }
    }

    /// 距離がmax_distance以下の読みを（距離, 添字）の昇順で返す。
    fn matching(&self, input: &[char], max_distance: usize) -> Vec<(usize, usize)> {
        let input_mask = char_mask(input);
        // 片方にだけ現れる文字（の要約ビット）の数は距離の下限になる。
        let within = |mask: u64| {
            (input_mask & !mask)
                .count_ones()
                .max((mask & !input_mask).count_ones()) as usize
                <= max_distance
        };
        let mut matched: Vec<(usize, usize)> = Vec::new();
        let mut rows = (Vec::new(), Vec::new());
        if self.index.get().is_none() && !self.searched.swap(true, Ordering::Relaxed) {
            for (index, (reading, _)) in self.readings.iter().enumerate() {
                let length = reading.chars().count();
                if length.abs_diff(input.len()) > max_distance
                    || !within(reading.chars().fold(0, add_to_mask))
                {
                    continue;
                }
                if let Some(distance) =
                    levenshtein(input, reading.chars(), length, max_distance, &mut rows)
                {
                    matched.push((distance, index));
                }
            }
        } else {
            let index = self.index.get_or_init(|| self.build_index());
            let lengths = input.len().saturating_sub(max_distance)..=input.len() + max_distance;
            for indexes in index.by_length.range(lengths).map(|(_, indexes)| indexes) {
                for &position in indexes {
                    if !within(index.masks[position]) {
                        continue;
                    }
                    let chars = &index.chars[position];
                    if let Some(distance) = levenshtein(
                        input,
                        chars.iter().copied(),
                        chars.len(),
                        max_distance,
                        &mut rows,
                    ) {
                        matched.push((distance, position));
                    }
                }
            }
        }
        matched.sort_unstable();
        matched
    }

    /// 入力と読みの編集距離（コードポイント単位のLevenshtein距離）が
    /// max_distance以下の候補を返す。順序は距離の昇順→読みの昇順→元の行順。
    /// 距離は順序でのみ表し、scoreはTSVの重みのままにする。
    pub fn lookup_packet(
        &self,
        input: &Packet,
        limit: usize,
        max_distance: usize,
    ) -> Result<Packet, CoreError> {
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(CoreError::new(
                "invalid-config",
                "limit must be an integer between 1 and 1024",
            ));
        }
        if max_distance > MAX_DISTANCE {
            return Err(CoreError::new(
                "invalid-config",
                "maxDistance must be an integer between 0 and 3",
            ));
        }
        input
            .validate()
            .map_err(|error| CoreError::new("invalid-packet", error.to_string()))?;
        let Candidate::Text { text, .. } = &input.root else {
            return Err(CoreError::new("invalid-root", "fuzzy lookup requires Text"));
        };
        if text.chars().count() > MAX_CODE_POINTS {
            return Err(CoreError::new(
                "dictionary-input-limit",
                "input exceeds 4096 code points",
            ));
        }
        let mut options: Vec<ChoiceOption> = Vec::new();
        if !text.is_empty() {
            let input: Vec<char> = text.chars().collect();
            // 距離の昇順→読みの昇順（添字の昇順）→同一読み内は元の行順。
            let matched = self.matching(&input, max_distance);
            options = matched
                .iter()
                .flat_map(|&(_, index)| &self.readings[index].1)
                .take(limit)
                .map(|entry| ChoiceOption {
                    value: Candidate::Text {
                        text: entry.surface.clone(),
                        meta: None,
                    },
                    score: Some(entry.score),
                })
                .collect();
        }
        Ok(Packet::new(Candidate::Choice { options }))
    }

    /// Data / NoOutputへ適用する純粋なラッパー。準備済みNodeも同じ処理を使う。
    pub fn lookup_output(
        &self,
        input: &OutputValue,
        limit: usize,
        max_distance: usize,
    ) -> Result<OutputValue, CoreError> {
        match input {
            OutputValue::Data(packet) => self
                .lookup_packet(packet, limit, max_distance)
                .map(|packet| OutputValue::Data(Arc::new(packet))),
            OutputValue::NoOutput => Ok(OutputValue::NoOutput),
        }
    }
}

/// 文字の集合を64ビットに要約する。片方の要約にだけ立つビットの文字は
/// もう片方に含まれないため、その数は編集距離の下限になる。
fn char_mask(chars: &[char]) -> u64 {
    chars.iter().copied().fold(0, add_to_mask)
}

fn add_to_mask(mask: u64, c: char) -> u64 {
    mask | 1 << ((c as u32).wrapping_mul(0x9E37_79B1) >> 26)
}

/// コードポイント単位のLevenshtein距離。`max` を超える場合は None。
/// 長さ差による打ち切りと、帯状DP＋行最小値による早期終了で絞る。
/// `b` は長さ `m` のコードポイント列。`rows` は呼び出し間で使い回す作業領域で、値は毎回初期化する。
fn levenshtein(
    a: &[char],
    b: impl Iterator<Item = char>,
    m: usize,
    max: usize,
    rows: &mut (Vec<usize>, Vec<usize>),
) -> Option<usize> {
    if a.len().abs_diff(m) > max {
        return None;
    }
    let inf = max + 1;
    let n = a.len();
    let (prev, cur) = rows;
    prev.clear();
    prev.extend((0..=n).map(|i| if i <= max { i } else { inf }));
    cur.clear();
    cur.resize(n + 1, inf);
    for (j, b) in (1..=m).zip(b) {
        let lo = j.saturating_sub(max);
        let hi = (j + max).min(n);
        if lo == 0 {
            cur[0] = j;
        } else {
            cur[lo - 1] = inf;
        }
        if hi < n {
            cur[hi + 1] = inf;
        }
        for i in lo.max(1)..=hi {
            let cost = usize::from(a[i - 1] != b);
            cur[i] = (prev[i] + 1).min(cur[i - 1] + 1).min(prev[i - 1] + cost);
            if cur[i] > max {
                cur[i] = inf;
            }
        }
        std::mem::swap(prev, cur);
        if prev[lo..=hi].iter().all(|&value| value > max) {
            return None;
        }
    }
    let distance = prev[n];
    (distance <= max).then_some(distance)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DictionaryFuzzy;
struct PreparedDictionaryFuzzy {
    dictionary: FuzzyDictionary,
    limit: usize,
    max_distance: usize,
}

fn config_parts(config: &serde_json::Value) -> Result<(&str, usize, usize), CoreError> {
    let object = config
        .as_object()
        .ok_or_else(|| CoreError::new("invalid-config", "expected an object"))?;
    if object.len() != 3
        || !object.contains_key("path")
        || !object.contains_key("limit")
        || !object.contains_key("maxDistance")
    {
        return Err(CoreError::new(
            "invalid-config",
            "expected only path, limit and maxDistance",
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
    let max_distance = object["maxDistance"]
        .as_u64()
        .filter(|distance| *distance <= MAX_DISTANCE as u64)
        .ok_or_else(|| {
            CoreError::new(
                "invalid-config",
                "maxDistance must be an integer between 0 and 3",
            )
        })? as usize;
    Ok((path, limit, max_distance))
}

impl Node for DictionaryFuzzy {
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
        definition.default_config =
            serde_json::json!({"path":"dictionary.tsv","limit":64,"maxDistance":1});
        definition.config_schema = serde_json::json!({"type":"object","required":["path","limit","maxDistance"],"additionalProperties":false,"properties":{"path":{"type":"string","minLength":1,"description":"明示Hostルート基準の相対名。区切りは /"},"limit":{"type":"integer","minimum":1,"maximum":1024},"maxDistance":{"type":"integer","minimum":0,"maximum":3}}});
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
        let (path, limit, max_distance) = config_parts(config)?;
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
        let dictionary = FuzzyDictionary::from_tsv_bytes(&bytes)?;
        Ok(Some(Arc::new(PreparedDictionaryFuzzy {
            dictionary,
            limit,
            max_distance,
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
impl PreparedNode for PreparedDictionaryFuzzy {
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
            self.dictionary
                .lookup_output(input, self.limit, self.max_distance)?,
        )]
        .into())
    }
}
