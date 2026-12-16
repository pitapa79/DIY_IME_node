//! 未採用の実験ノード。キー配列を考慮した重み付き誤入力候補生成。
//! 契約は examples/nodes/text_typo_candidates/README.md（対象Issue #144、提案 #143）。
//!
//! 入力文字列から「本当はこう打ちたかったのでは」という訂正候補を作り、原文と並べて
//! スコア付きの Choice として出す。候補の妥当性は、設定した単位（ローマ字の音節など）へ
//! 区切れるかで判定する。設定 `dictionary` に辞書（text.dictionary-exact と同じTSV）を
//! 指定すると、候補を既定のローマ字表でかなに直し、辞書の読みで覆える文字数が原文より
//! 増えるものだけを残して、その増加分から訂正コストを引いた値の大きい順に並べる。
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use serde_json::{Map, Value, json};

use crate::{
    Candidate, ChoiceOption, Packet,
    node::{
        CoreError, InputPort, Inputs, Node, NodeDefinition, OutputValue, Outputs, Port,
        PrepareResources, PreparedNode, RootConstraint, RunContext,
    },
    nodes::{
        dictionary_exact::{MAX_FILE_BYTES, collect_entries},
        romaji,
    },
};

pub const KIND: &str = "experimental.text-typo-candidates";
/// 原文と上位の訂正候補を Text で出す口。`r0` が原文、`r1`〜`r3` が訂正候補。
pub const RANK_PORTS: [&str; 4] = ["r0", "r1", "r2", "r3"];
pub const MAX_LIMIT: u64 = 64;
pub const MAX_EDITS: u64 = 2;
pub const MAX_LENGTH: u64 = 256;
pub const MAX_PROTECT_TAIL: u64 = 16;
pub const MAX_KEYS: usize = 256;
pub const MAX_PAIRS: usize = 1024;
pub const MAX_UNITS: usize = 1024;
pub const MAX_UNIT_CHARS: usize = 8;
pub const MAX_COST: f64 = 100.0;
pub const MAX_COORDINATE: f64 = 1000.0;
/// 探索で保持する文字列の上限。超えたら以降の展開をやめる（順序は決定的）。
pub const MAX_STATES: usize = 20_000;

const ROMAJI_TABLE: &str = include_str!("../romaji/default_table.tsv");

/// プリセット配列。各行は (行の文字, 行の左端のx座標)。y は行番号。
/// 位置はキーの中心で、1.0 がキー1個分。行のずれは一般的な ANSI/JIS キーボードに合わせた。
const QWERTY: [(&str, f64); 3] = [
    ("qwertyuiop", 0.0),
    ("asdfghjkl;", 0.25),
    ("zxcvbnm,./", 0.75),
];
const DVORAK: [(&str, f64); 3] = [
    ("',.pyfgcrl", 0.0),
    ("aoeuidhtns", 0.25),
    (";qjkxbmwvz", 0.75),
];
/// 大西配列（https://o24.works/layout/）。
const ONISHI: [(&str, f64); 3] = [
    ("qlu,.fwryp", 0.0),
    ("eioa-ktnsh", 0.25),
    ("zxcv;gdmjb", 0.75),
];
/// QWERTY・Dvorak の `-` は数字段の右寄り（`0` の右）。
const QWERTY_EXTRA: [(char, f64, f64); 1] = [('-', 9.5, -1.0)];
const DVORAK_EXTRA: [(char, f64, f64); 1] = [('-', 10.25, 1.0)];

#[derive(Debug, Clone, Copy)]
struct Costs {
    substitution: f64,
    transposition: f64,
    omission: f64,
    doubled: f64,
    intrusion: f64,
}

/// 区切りの単位。ローマ字のように「単位の並び＋末尾は単位の途中まで」を妥当とみなす。
#[derive(Debug, Clone)]
struct Units {
    units: BTreeSet<String>,
    prefixes: BTreeSet<String>,
    alphabet: BTreeSet<char>,
    max_chars: usize,
    /// ローマ字の促音（同じ子音の連続）を1文字の単位として許す。
    geminate: bool,
}

impl Units {
    fn new(list: impl IntoIterator<Item = String>, geminate: bool) -> Self {
        let units: BTreeSet<String> = list.into_iter().collect();
        let mut prefixes = BTreeSet::new();
        let mut alphabet = BTreeSet::new();
        let mut max_chars = 0;
        for unit in &units {
            let chars: Vec<char> = unit.chars().collect();
            max_chars = max_chars.max(chars.len());
            alphabet.extend(chars.iter().copied());
            for end in 1..chars.len() {
                prefixes.insert(chars[..end].iter().collect());
            }
        }
        Self {
            units,
            prefixes,
            alphabet,
            max_chars,
            geminate,
        }
    }

    fn romaji() -> Self {
        let mut list: Vec<String> = ROMAJI_TABLE
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .filter_map(|line| line.split('\t').next())
            .map(str::to_owned)
            .collect();
        list.extend(["n", "nn", "n'"].map(String::from));
        Self::new(list, true)
    }

    /// 訂正で、どの単位にも使われない文字（記号など）を新しく持ち込んでいないか。
    /// 単位外の文字は区切りの判定を素通りするため、これを止めないと記号への置換が
    /// すべて妥当に見えてしまう。原文にあった単位外の文字は、その個数まで残してよい。
    fn introduces_no_stray(&self, original: &[char], candidate: &[char]) -> bool {
        let mut budget: BTreeMap<char, usize> = BTreeMap::new();
        for c in original {
            let c = c.to_ascii_lowercase();
            if !self.alphabet.contains(&c) {
                *budget.entry(c).or_default() += 1;
            }
        }
        candidate.iter().all(|c| {
            let c = c.to_ascii_lowercase();
            if self.alphabet.contains(&c) {
                return true;
            }
            match budget.get_mut(&c) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    true
                }
                _ => false,
            }
        })
    }

    /// 文字列を単位へ区切れるか。単位に使われない文字は1文字の単位として通す。
    /// 末尾は単位の途中（入力途中のローマ字など）でもよい。ASCII英字の大小は区別しない。
    fn accepts(&self, text: &[char]) -> bool {
        let chars: Vec<char> = text.iter().map(char::to_ascii_lowercase).collect();
        let n = chars.len();
        let mut reach = vec![false; n + 1];
        reach[0] = true;
        for i in 0..n {
            if !reach[i] {
                continue;
            }
            if !self.alphabet.contains(&chars[i]) {
                reach[i + 1] = true;
                continue;
            }
            if self.geminate
                && chars[i].is_ascii_lowercase()
                && !matches!(chars[i], 'a' | 'i' | 'u' | 'e' | 'o' | 'n')
                && chars.get(i + 1) == Some(&chars[i])
            {
                reach[i + 1] = true;
            }
            for len in 1..=self.max_chars.min(n - i) {
                let piece: String = chars[i..i + len].iter().collect();
                if self.units.contains(&piece) {
                    reach[i + len] = true;
                } else if i + len == n && self.prefixes.contains(&piece) {
                    return true;
                }
            }
        }
        reach[n]
    }
}

/// 辞書の読みの集合。候補をかなに直したとき、読みで覆える文字数を数えるのに使う。
#[derive(Debug, Clone, Default)]
pub struct Lexicon {
    readings: HashSet<String>,
    /// 読みの真の接頭辞。入力の末尾だけは打ちかけの言葉として数える。
    prefixes: HashSet<String>,
    max_chars: usize,
}

impl Lexicon {
    /// text.dictionary-exact と同じ全件検証を通過した辞書から作る。
    pub fn from_tsv_bytes(bytes: &[u8]) -> Result<Self, CoreError> {
        let mut lexicon = Self::default();
        for reading in collect_entries(bytes)?.into_keys() {
            let chars: Vec<char> = reading.chars().collect();
            lexicon.max_chars = lexicon.max_chars.max(chars.len());
            for end in 1..chars.len() {
                lexicon.prefixes.insert(chars[..end].iter().collect());
            }
            lexicon.readings.insert(reading);
        }
        Ok(lexicon)
    }

    /// ローマ字を既定表で確定変換したかな文字列。
    fn kana(text: &[char]) -> Vec<char> {
        let text: String = text.iter().collect();
        match romaji::convert(&text, romaji::Mode::Finalize, &romaji::Config::default()) {
            Ok(converted) => converted
                .text
                .chars()
                .chain(converted.pending.chars())
                .collect(),
            Err(_) => text.chars().collect(),
        }
    }

    /// かな文字列のうち、重ならない辞書の読みで覆える最大の文字数。
    /// 末尾の区間だけは読みの接頭辞（打ちかけ）でもよい。
    pub fn coverage(&self, kana: &[char]) -> usize {
        let n = kana.len();
        let mut best = vec![0usize; n + 1];
        let mut piece = String::new();
        for start in 0..n {
            best[start + 1] = best[start + 1].max(best[start]);
            piece.clear();
            for end in start + 1..=n.min(start + self.max_chars) {
                piece.push(kana[end - 1]);
                if self.readings.contains(&piece) || (end == n && self.prefixes.contains(&piece)) {
                    best[end] = best[end].max(best[start] + (end - start));
                }
            }
        }
        best[n]
    }

    /// ローマ字の文字列を変換して覆える文字数を数える。
    pub fn romaji_coverage(&self, text: &[char]) -> usize {
        self.coverage(&Self::kana(text))
    }
}

/// 配列・誤入力モデルと探索設定。設定から一度だけ組み立て、実行間で共有する。
#[derive(Debug, Clone)]
pub struct TypoModel {
    coordinates: BTreeMap<char, (f64, f64)>,
    pairs: BTreeMap<(char, char), f64>,
    alphabet: Vec<char>,
    neighbor_distance: f64,
    costs: Costs,
    units: Option<Units>,
    max_edits: usize,
    max_cost: f64,
    limit: usize,
    max_length: usize,
    protect_tail: usize,
    /// 辞書の資源名。null なら辞書を使わない。
    dictionary: Option<String>,
    /// prepare で読み込んだ辞書。
    lexicon: Option<Arc<Lexicon>>,
}

/// 生成した訂正候補。cost は小さいほど元の入力に近い。score は出力の Choice に付ける
/// 値（大きいほど良い）で、辞書なしでは −cost、辞書ありでは（辞書で覆える文字数の増加 − cost）。
#[derive(Debug, Clone, PartialEq)]
pub struct Correction {
    pub text: String,
    pub cost: f64,
    pub score: f64,
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::new("invalid-config", message)
}

fn single_char(value: &Value, what: &str) -> Result<char, CoreError> {
    let text = value
        .as_str()
        .ok_or_else(|| invalid(format!("{what} must be a string of one code point")))?;
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Ok(c),
        _ => Err(invalid(format!("{what} must be exactly one code point"))),
    }
}

fn number(value: &Value, what: &str, min_exclusive: f64, max: f64) -> Result<f64, CoreError> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && *v > min_exclusive && *v <= max)
        .ok_or_else(|| {
            invalid(format!(
                "{what} must be a number in ({min_exclusive}, {max}]"
            ))
        })
}

fn integer(value: &Value, what: &str, min: u64, max: u64) -> Result<usize, CoreError> {
    value
        .as_u64()
        .filter(|v| (min..=max).contains(v))
        .map(|v| v as usize)
        .ok_or_else(|| invalid(format!("{what} must be an integer between {min} and {max}")))
}

fn exact_keys(object: &Map<String, Value>, keys: &[&str], what: &str) -> Result<(), CoreError> {
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err(invalid(format!(
            "{what} requires exactly: {}",
            keys.join(", ")
        )));
    }
    Ok(())
}

fn preset(rows: &[(&str, f64); 3], extra: &[(char, f64, f64)]) -> BTreeMap<char, (f64, f64)> {
    let mut map = BTreeMap::new();
    for (y, (row, offset)) in rows.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            map.insert(c, (offset + x as f64, y as f64));
        }
    }
    for (c, x, y) in extra {
        map.insert(*c, (*x, *y));
    }
    map
}

pub fn default_config() -> Value {
    json!({
        "layout": "qwerty",
        "keys": {},
        "pairs": [],
        "neighborDistance": 1.5,
        "costs": {
            "substitution": 1.0,
            "transposition": 0.8,
            "omission": 1.5,
            "doubled": 0.5,
            "intrusion": 0.8
        },
        "units": "romaji",
        "maxEdits": 1,
        "maxCost": 2.0,
        "limit": 16,
        "maxLength": 64,
        "protectTail": 0,
        "dictionary": null
    })
}

impl TypoModel {
    /// 完全な設定オブジェクトを検証してモデルを組み立てる。部分設定は受け付けない。
    pub fn from_config(config: &Value) -> Result<Self, CoreError> {
        let object = config
            .as_object()
            .ok_or_else(|| invalid("config must be an object"))?;
        exact_keys(
            object,
            &[
                "layout",
                "keys",
                "pairs",
                "neighborDistance",
                "costs",
                "units",
                "maxEdits",
                "maxCost",
                "limit",
                "maxLength",
                "protectTail",
                "dictionary",
            ],
            "config",
        )?;
        let layout = object["layout"]
            .as_str()
            .ok_or_else(|| invalid("layout must be a string"))?;
        let keys = object["keys"]
            .as_object()
            .ok_or_else(|| invalid("keys must be an object"))?;
        if layout != "custom" && !keys.is_empty() {
            return Err(invalid("keys can be set only when layout is custom"));
        }
        let coordinates = match layout {
            "qwerty" => preset(&QWERTY, &QWERTY_EXTRA),
            "dvorak" => preset(&DVORAK, &DVORAK_EXTRA),
            "onishi" => preset(&ONISHI, &[]),
            "none" => BTreeMap::new(),
            "custom" => {
                if keys.is_empty() || keys.len() > MAX_KEYS {
                    return Err(invalid(format!(
                        "custom layout requires 1 to {MAX_KEYS} keys"
                    )));
                }
                let mut map = BTreeMap::new();
                for (key, position) in keys {
                    let c = single_char(&Value::String(key.clone()), "key")?;
                    let pair = position
                        .as_array()
                        .filter(|pair| pair.len() == 2)
                        .ok_or_else(|| invalid("key position must be [x, y]"))?;
                    let coordinate = |value: &Value| {
                        value
                            .as_f64()
                            .filter(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
                            .ok_or_else(|| {
                                invalid(format!(
                                    "key coordinates must be finite numbers within ±{MAX_COORDINATE}"
                                ))
                            })
                    };
                    map.insert(c, (coordinate(&pair[0])?, coordinate(&pair[1])?));
                }
                map
            }
            _ => {
                return Err(invalid(
                    "layout must be qwerty, dvorak, onishi, custom or none",
                ));
            }
        };
        let pair_list = object["pairs"]
            .as_array()
            .filter(|list| list.len() <= MAX_PAIRS)
            .ok_or_else(|| invalid(format!("pairs must be an array of up to {MAX_PAIRS}")))?;
        let mut pairs = BTreeMap::new();
        for entry in pair_list {
            let entry = entry
                .as_object()
                .ok_or_else(|| invalid("each pair must be an object"))?;
            exact_keys(entry, &["intended", "typed", "cost"], "pair")?;
            let intended = single_char(&entry["intended"], "intended")?;
            let typed = single_char(&entry["typed"], "typed")?;
            if intended == typed {
                return Err(invalid("intended and typed must differ"));
            }
            let cost = number(&entry["cost"], "pair cost", 0.0, MAX_COST)?;
            if pairs.insert((intended, typed), cost).is_some() {
                return Err(invalid("duplicate intended/typed pair"));
            }
        }
        let neighbor_distance = number(&object["neighborDistance"], "neighborDistance", 0.0, 10.0)?;
        let costs = object["costs"]
            .as_object()
            .ok_or_else(|| invalid("costs must be an object"))?;
        exact_keys(
            costs,
            &[
                "substitution",
                "transposition",
                "omission",
                "doubled",
                "intrusion",
            ],
            "costs",
        )?;
        let cost = |key: &str| number(&costs[key], key, 0.0, MAX_COST);
        let costs = Costs {
            substitution: cost("substitution")?,
            transposition: cost("transposition")?,
            omission: cost("omission")?,
            doubled: cost("doubled")?,
            intrusion: cost("intrusion")?,
        };
        let units = match &object["units"] {
            Value::String(name) if name == "romaji" => Some(Units::romaji()),
            Value::String(name) if name == "none" => None,
            Value::Array(list) => {
                if list.is_empty() || list.len() > MAX_UNITS {
                    return Err(invalid(format!("units must list 1 to {MAX_UNITS} strings")));
                }
                let mut seen = BTreeSet::new();
                for unit in list {
                    let unit = unit
                        .as_str()
                        .filter(|u| (1..=MAX_UNIT_CHARS).contains(&u.chars().count()))
                        .ok_or_else(|| {
                            invalid(format!(
                                "each unit must be a string of 1 to {MAX_UNIT_CHARS} code points"
                            ))
                        })?;
                    if !seen.insert(unit.to_ascii_lowercase()) {
                        return Err(invalid("duplicate unit"));
                    }
                }
                Some(Units::new(seen, false))
            }
            _ => return Err(invalid("units must be romaji, none or an array of strings")),
        };
        let max_cost = object["maxCost"]
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..=MAX_COST).contains(v))
            .ok_or_else(|| invalid(format!("maxCost must be a number in [0, {MAX_COST}]")))?;
        let mut alphabet: BTreeSet<char> = coordinates.keys().copied().collect();
        for (intended, typed) in pairs.keys() {
            alphabet.insert(*intended);
            alphabet.insert(*typed);
        }
        let dictionary = match &object["dictionary"] {
            Value::Null => None,
            Value::String(path)
                if !path.is_empty() && path.len() <= 4096 && !path.contains('\0') =>
            {
                Some(path.clone())
            }
            _ => {
                return Err(invalid(
                    "dictionary must be null or a nonempty resource name up to 4096 UTF-8 bytes",
                ));
            }
        };
        Ok(Self {
            coordinates,
            pairs,
            alphabet: alphabet.into_iter().collect(),
            neighbor_distance,
            costs,
            units,
            max_edits: integer(&object["maxEdits"], "maxEdits", 0, MAX_EDITS)?,
            max_cost,
            limit: integer(&object["limit"], "limit", 1, MAX_LIMIT)?,
            max_length: integer(&object["maxLength"], "maxLength", 1, MAX_LENGTH)?,
            protect_tail: integer(&object["protectTail"], "protectTail", 0, MAX_PROTECT_TAIL)?,
            dictionary,
            lexicon: None,
        })
    }

    /// 読み込んだ辞書を持たせる。辞書を使う設定では、実行前に必要。
    pub fn with_lexicon(mut self, lexicon: Lexicon) -> Self {
        self.lexicon = Some(Arc::new(lexicon));
        self
    }

    /// 設定の辞書の資源名（null なら None）。
    pub fn dictionary(&self) -> Option<&str> {
        self.dictionary.as_deref()
    }

    /// `intended` を打つつもりで `typed` を押してしまう近さ。直接指定が座標より優先。
    /// 近くない（または未登録のキー）なら None。
    fn closeness(&self, intended: char, typed: char) -> Option<f64> {
        if let Some(cost) = self.pairs.get(&(intended, typed)) {
            return Some(*cost);
        }
        let (a, b) = (
            self.coordinates.get(&intended)?,
            self.coordinates.get(&typed)?,
        );
        let distance = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        (distance > 0.0 && distance <= self.neighbor_distance).then_some(distance)
    }

    /// 1回の訂正でたどれる候補（意図した文字列, 追加コスト）。
    fn one_edit(&self, typed: &[char], mut emit: impl FnMut(Vec<char>, f64)) {
        let n = typed.len();
        let editable = n.saturating_sub(self.protect_tail);
        if n == 0 || editable == 0 {
            return;
        }
        for i in 0..editable {
            // 置換: 本当は c を打つつもりだった。
            for &c in &self.alphabet {
                if c == typed[i] {
                    continue;
                }
                if let Some(close) = self.closeness(c, typed[i]) {
                    let mut next = typed.to_vec();
                    next[i] = c;
                    emit(next, self.costs.substitution * close);
                }
            }
            // 隣接打鍵の順序逆転。
            if i + 1 < editable && typed[i] != typed[i + 1] {
                let mut next = typed.to_vec();
                next.swap(i, i + 1);
                emit(next, self.costs.transposition);
            }
            // 二重打鍵: 同じ文字の連続から1つ取り除く。
            if i + 1 < n && typed[i] == typed[i + 1] {
                let mut next = typed.to_vec();
                next.remove(i);
                emit(next, self.costs.doubled);
            }
            // 隣接キーの巻き込み: 前後の文字のキーの近くにある余分な1打鍵。
            let neighbours = [i.checked_sub(1), (i + 1 < n).then_some(i + 1)];
            let closest = neighbours
                .into_iter()
                .flatten()
                .filter(|&j| typed[j] != typed[i])
                .filter_map(|j| self.closeness(typed[j], typed[i]))
                .min_by(f64::total_cmp);
            if let Some(close) = closest {
                let mut next = typed.to_vec();
                next.remove(i);
                emit(next, self.costs.intrusion * close);
            }
        }
        // 打鍵漏れ: 位置 p に打つべき文字が抜けた。
        for p in 0..=editable {
            for &c in &self.alphabet {
                let mut next = typed.to_vec();
                next.insert(p, c);
                emit(next, self.costs.omission);
            }
        }
    }

    /// 訂正候補を、コストの小さい順→文字列のコードポイント順で返す。原文は含めない。
    pub fn corrections(&self, input: &str) -> Vec<Correction> {
        let original: Vec<char> = input.chars().collect();
        if original.is_empty() || original.len() > self.max_length || self.max_edits == 0 {
            return Vec::new();
        }
        let mut best: BTreeMap<Vec<char>, f64> = BTreeMap::new();
        best.insert(original.clone(), 0.0);
        let mut frontier = vec![(original.clone(), 0.0)];
        'levels: for _ in 0..self.max_edits {
            let mut next_frontier: BTreeMap<Vec<char>, f64> = BTreeMap::new();
            for (text, cost) in &frontier {
                let mut full = false;
                self.one_edit(text, |candidate, added| {
                    let total = cost + added;
                    if full || total > self.max_cost + 1e-9 {
                        return;
                    }
                    match best.get(&candidate) {
                        Some(known) if *known <= total => return,
                        None if best.len() >= MAX_STATES => {
                            full = true;
                            return;
                        }
                        _ => {}
                    }
                    best.insert(candidate.clone(), total);
                    next_frontier.insert(candidate, total);
                });
                if full {
                    break 'levels;
                }
            }
            frontier = next_frontier.into_iter().collect();
            frontier.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        }
        let found: Vec<(Vec<char>, f64)> = best
            .into_iter()
            .filter(|(text, _)| *text != original)
            .filter(|(text, _)| {
                self.units.as_ref().is_none_or(|units| {
                    units.accepts(text) && units.introduces_no_stray(&original, text)
                })
            })
            .collect();
        // 浮動小数の誤差で同じ候補のスコアが揺れないよう丸める。
        let round = |value: f64| (value * 1e9).round() / 1e9;
        let mut scored: Vec<Correction> = match &self.lexicon {
            None => found
                .into_iter()
                .map(|(text, cost)| Correction {
                    text: text.into_iter().collect(),
                    cost: round(cost),
                    score: if cost == 0.0 { 0.0 } else { -round(cost) },
                })
                .collect(),
            Some(lexicon) => {
                // 辞書で覆える文字数が原文より増える候補だけを残す。
                let base = lexicon.romaji_coverage(&original);
                found
                    .into_iter()
                    .filter_map(|(text, cost)| {
                        let gain = lexicon.romaji_coverage(&text).checked_sub(base)?;
                        (gain > 0).then(|| Correction {
                            text: text.into_iter().collect(),
                            cost: round(cost),
                            score: round(gain as f64 - cost),
                        })
                    })
                    .collect()
            }
        };
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.cost.total_cmp(&b.cost))
                .then_with(|| a.text.cmp(&b.text))
        });
        scored.truncate(self.limit);
        scored
    }

    fn run(&self, input: Option<&OutputValue>) -> Result<Outputs, CoreError> {
        let input = input
            .ok_or_else(|| CoreError::new("missing-input", "required input in was not provided"))?;
        let packet = match input {
            OutputValue::NoOutput => {
                return Ok(std::iter::once("out")
                    .chain(RANK_PORTS)
                    .map(|port| (port.to_owned(), OutputValue::NoOutput))
                    .collect());
            }
            OutputValue::Data(packet) => packet,
        };
        packet
            .validate()
            .map_err(|error| CoreError::new("invalid-packet", error.to_string()))?;
        let Candidate::Text { text, .. } = &packet.root else {
            return Err(CoreError::new(
                "invalid-root",
                "this node requires a Text root",
            ));
        };
        if self.dictionary.is_some() && self.lexicon.is_none() {
            return Err(CoreError::new(
                "dictionary-not-prepared",
                "prepare the dictionary with explicit Host resources before execution",
            ));
        }
        let corrections = self.corrections(text);
        let text_packet = |value: &str| {
            OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
                text: value.to_owned(),
                meta: None,
            })))
        };
        let mut options = vec![ChoiceOption {
            value: Candidate::Text {
                text: text.clone(),
                meta: None,
            },
            score: Some(0.0),
        }];
        options.extend(corrections.iter().map(|correction| ChoiceOption {
            value: Candidate::Text {
                text: correction.text.clone(),
                meta: None,
            },
            score: Some(correction.score),
        }));
        let mut outputs: Outputs = [(
            "out".to_owned(),
            OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options }))),
        )]
        .into();
        outputs.insert("r0".to_owned(), text_packet(text));
        for (rank, port) in RANK_PORTS.iter().enumerate().skip(1) {
            outputs.insert(
                (*port).to_owned(),
                corrections
                    .get(rank - 1)
                    .map_or(OutputValue::NoOutput, |c| text_packet(&c.text)),
            );
        }
        Ok(outputs)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TextTypoCandidates;

struct PreparedTypoCandidates(TypoModel);

impl PreparedNode for PreparedTypoCandidates {
    fn execute(&self, _: RunContext<'_>, inputs: &Inputs) -> Result<Outputs, CoreError> {
        self.0.run(inputs.get("in"))
    }
}

impl Node for TextTypoCandidates {
    fn definition(&self) -> NodeDefinition {
        let text_port = |id: &str| {
            Port::packet(id)
                .with_language("ja-Latn")
                .with_root(RootConstraint::Text)
        };
        let mut outputs = vec![
            Port::packet("out")
                .with_language("ja-Latn")
                .with_root(RootConstraint::Choice),
        ];
        outputs.extend(RANK_PORTS.iter().map(|id| text_port(id)));
        let mut definition =
            NodeDefinition::new(KIND, 1, vec![InputPort::required(text_port("in"))], outputs);
        let cost = json!({"type":"number","exclusiveMinimum":0,"maximum":MAX_COST});
        definition.default_config = default_config();
        definition.config_schema = json!({
            "type":"object",
            "additionalProperties":false,
            "required":["layout","keys","pairs","neighborDistance","costs","units","maxEdits","maxCost","limit","maxLength","protectTail","dictionary"],
            "properties":{
                "layout":{"enum":["qwerty","dvorak","onishi","custom","none"],"description":"キー配列。custom は keys の座標を使う"},
                "keys":{"type":"object","maxProperties":MAX_KEYS,"description":"custom のときだけ。1文字→[x, y]（キー1個分が1.0）","additionalProperties":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}}},
                "pairs":{"type":"array","maxItems":MAX_PAIRS,"description":"方向付きの近さ。intended を打つつもりで typed を押す近さ（座標より優先）","items":{"type":"object","additionalProperties":false,"required":["intended","typed","cost"],"properties":{"intended":{"type":"string"},"typed":{"type":"string"},"cost":cost}}},
                "neighborDistance":{"type":"number","exclusiveMinimum":0,"maximum":10,"description":"この距離以下のキーを隣とみなす"},
                "costs":{"type":"object","additionalProperties":false,"required":["substitution","transposition","omission","doubled","intrusion"],"properties":{"substitution":cost,"transposition":cost,"omission":cost,"doubled":cost,"intrusion":cost}},
                "units":{"description":"候補の妥当性。romaji・none・単位の文字列の配列","anyOf":[{"enum":["romaji","none"]},{"type":"array","minItems":1,"maxItems":MAX_UNITS,"items":{"type":"string","minLength":1}}]},
                "maxEdits":{"type":"integer","minimum":0,"maximum":MAX_EDITS},
                "maxCost":{"type":"number","minimum":0,"maximum":MAX_COST},
                "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT},
                "maxLength":{"type":"integer","minimum":1,"maximum":MAX_LENGTH},
                "protectTail":{"type":"integer","minimum":0,"maximum":MAX_PROTECT_TAIL},
                "dictionary":{"type":["string","null"],"minLength":1,"description":"辞書TSVの資源名（明示Hostルート基準の相対名）。null で辞書を使わない"}
            }
        });
        definition
    }

    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        TypoModel::from_config(config).map(|_| ())
    }

    fn prepare(
        &self,
        config: &Value,
        resources: &mut dyn PrepareResources,
    ) -> Result<Option<Arc<dyn PreparedNode>>, CoreError> {
        let mut model = TypoModel::from_config(config)?;
        if let Some(path) = model.dictionary() {
            let bytes = resources.read(path, MAX_FILE_BYTES).map_err(|error| {
                let code = match error.code.as_str() {
                    "resource-unavailable" | "resource-path" => "dictionary-path",
                    "resource-limit" => "dictionary-limit",
                    "resource-read" | "resource-busy" | "resource-deadline"
                    | "resource-platform" => "dictionary-read",
                    _ => &error.code,
                };
                CoreError::new(code, error.message)
            })?;
            model = model.with_lexicon(Lexicon::from_tsv_bytes(&bytes)?);
        }
        Ok(Some(Arc::new(PreparedTypoCandidates(model))))
    }

    fn execute(
        &self,
        _: RunContext<'_>,
        inputs: &Inputs,
        config: &Value,
    ) -> Result<Outputs, CoreError> {
        TypoModel::from_config(config)?.run(inputs.get("in"))
    }
}
