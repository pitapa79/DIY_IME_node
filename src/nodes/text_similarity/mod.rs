//! 未採用の実験ノード。契約はexamples/nodes/text_similarity/README.md。
use crate::{
    Candidate, Packet,
    node::{
        CoreError, InputPort, Inputs, Node, NodeDefinition, OutputValue, Outputs, Port,
        RootConstraint, RunContext,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
pub const KIND: &str = "experimental.text-similarity";
pub const MAX_CODE_POINTS: usize = 4096;
#[derive(Debug, Clone, Copy, Default)]
pub struct TextSimilarity;
fn settings(config: &Value) -> Result<(), CoreError> {
    let object = config
        .as_object()
        .ok_or_else(|| CoreError::new("invalid-config", "expected an object"))?;
    if !object.is_empty() {
        return Err(CoreError::new(
            "invalid-config",
            "this node declares no settings",
        ));
    }
    Ok(())
}
/// コードポイント単位のLevenshtein距離。
///
/// 共通の先頭と末尾は距離を変えないので除き、残りをMyers/Hyyröのビット並列法
/// （64行ずつのブロック）で数える。結果は2行DPと同じ値になる。
fn levenshtein(a: &[char], b: &[char]) -> usize {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    let (pattern, text) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if pattern.is_empty() {
        return text.len();
    }
    bit_parallel(pattern, text)
}
fn bit_parallel(pattern: &[char], text: &[char]) -> usize {
    let blocks = pattern.len().div_ceil(64);
    // 文字ごとに、パターン中でその文字が現れる位置のビット列（ブロック数ぶん）。
    let mut slots: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    let mut peq: Vec<u64> = Vec::new();
    for (index, ch) in pattern.iter().enumerate() {
        let slot = *slots.entry(*ch).or_insert_with(|| {
            peq.resize(peq.len() + blocks, 0);
            peq.len() / blocks - 1
        });
        peq[slot * blocks + index / 64] |= 1u64 << (index % 64);
    }
    let zeros = vec![0u64; blocks];
    let mut pv = vec![u64::MAX; blocks];
    let mut mv = vec![0u64; blocks];
    let last = blocks - 1;
    let last_bit = 1u64 << ((pattern.len() - 1) % 64);
    let mut score = pattern.len();
    for ch in text {
        let eqs = match slots.get(ch) {
            Some(slot) => &peq[slot * blocks..(slot + 1) * blocks],
            None => &zeros[..],
        };
        // 0行目は D[0][j] = j なので、先頭ブロックへの水平差分は常に +1。
        let mut hin: i8 = 1;
        for k in 0..blocks {
            let mut eq = eqs[k];
            let (p, m) = (pv[k], mv[k]);
            let xv = eq | m;
            if hin < 0 {
                eq |= 1;
            }
            let xh = (((eq & p).wrapping_add(p)) ^ p) | eq;
            let mut ph = m | !(xh | p);
            let mut mh = p & xh;
            let out_bit = if k == last { last_bit } else { 1u64 << 63 };
            let hout: i8 = if ph & out_bit != 0 {
                1
            } else if mh & out_bit != 0 {
                -1
            } else {
                0
            };
            ph <<= 1;
            mh <<= 1;
            if hin < 0 {
                mh |= 1;
            } else if hin > 0 {
                ph |= 1;
            }
            pv[k] = mh | !(xv | ph);
            mv[k] = ph & xv;
            hin = hout;
        }
        score = score.wrapping_add_signed(isize::from(hin));
    }
    score
}
fn similarity(a: &str, b: &str) -> String {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let max = a_chars.len().max(b_chars.len());
    if max == 0 {
        return "1".to_string();
    }
    let distance = levenshtein(&a_chars, &b_chars);
    let value = 1.0 - distance as f64 / max as f64;
    let formatted = format!("{value:.6}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}
fn text_of(packet: &crate::Packet) -> Result<&str, CoreError> {
    packet
        .validate()
        .map_err(|e| CoreError::new("invalid-packet", e.to_string()))?;
    let Candidate::Text { text, .. } = &packet.root else {
        return Err(CoreError::new("invalid-root", "expected Text"));
    };
    if text.chars().count() > MAX_CODE_POINTS {
        return Err(CoreError::new(
            "input-limit",
            "input exceeds 4096 code points",
        ));
    }
    Ok(text)
}
impl Node for TextSimilarity {
    fn definition(&self) -> NodeDefinition {
        let port = |id| {
            Port::packet(id)
                .with_language("ja")
                .with_root(RootConstraint::Text)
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
        definition.default_config = json!({});
        definition.config_schema = json!({"type":"object","additionalProperties":false});
        definition
    }
    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        settings(config)
    }
    fn execute(
        &self,
        _: RunContext<'_>,
        inputs: &Inputs,
        config: &Value,
    ) -> Result<Outputs, CoreError> {
        settings(config)?;
        let a = inputs
            .get("a")
            .ok_or_else(|| CoreError::new("missing-input", "required input: a"))?;
        let b = inputs
            .get("b")
            .ok_or_else(|| CoreError::new("missing-input", "required input: b"))?;
        let (OutputValue::Data(packet_a), OutputValue::Data(packet_b)) = (a, b) else {
            return Ok([("out".into(), OutputValue::NoOutput)].into());
        };
        let text_a = text_of(packet_a)?;
        let text_b = text_of(packet_b)?;
        Ok([(
            "out".into(),
            OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
                text: similarity(text_a, text_b),
                meta: None,
            }))),
        )]
        .into())
    }
}

#[cfg(test)]
mod levenshtein_tests {
    use super::levenshtein;

    fn reference(a: &[char], b: &[char]) -> usize {
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        let mut cur = vec![0; b.len() + 1];
        for (i, ca) in a.iter().enumerate() {
            cur[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let cost = usize::from(ca != cb);
                cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
            }
            std::mem::swap(&mut prev, &mut cur);
        }
        prev[b.len()]
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    fn random_text(rng: &mut Rng, alphabet: &[char], len: usize) -> Vec<char> {
        (0..len)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect()
    }

    #[test]
    fn matches_two_row_dp() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let alphabets: [&[char]; 3] = [
            &['a', 'b'],
            &['あ', 'い', 'う', 'え'],
            &['x', '漢', '字', '😀', 'ｶ', 'ﾞ', 'z', 'q'],
        ];
        for round in 0..3000 {
            let alphabet = alphabets[round % alphabets.len()];
            let max = [8, 70, 140, 300][rng.below(4)];
            let len = rng.below(max + 1);
            let a = random_text(&mut rng, alphabet, len);
            let b = if rng.below(3) == 0 {
                let mut b = a.clone();
                for _ in 0..rng.below(6) {
                    let at = rng.below(b.len() + 1);
                    match rng.below(3) {
                        0 => b.insert(at, alphabet[rng.below(alphabet.len())]),
                        1 if at < b.len() => {
                            b.remove(at);
                        }
                        _ if at < b.len() => b[at] = alphabet[rng.below(alphabet.len())],
                        _ => {}
                    }
                }
                b
            } else {
                let len = rng.below(max + 1);
                random_text(&mut rng, alphabet, len)
            };
            assert_eq!(levenshtein(&a, &b), reference(&a, &b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn block_boundaries() {
        for m in [1, 63, 64, 65, 127, 128, 129, 200] {
            for n in [0, 1, 63, 64, 65, 128, 129, 300] {
                let a: Vec<char> = (0..m).map(|i| if i % 3 == 0 { 'a' } else { 'b' }).collect();
                let b: Vec<char> = (0..n).map(|i| if i % 5 == 0 { 'a' } else { 'b' }).collect();
                assert_eq!(levenshtein(&a, &b), reference(&a, &b), "{m} {n}");
                let c: Vec<char> = (0..n).map(|_| 'c').collect();
                assert_eq!(levenshtein(&a, &c), reference(&a, &c), "{m} {n} disjoint");
            }
        }
    }
}
