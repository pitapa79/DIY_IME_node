//! Local measurement only (not committed). Counts Host range reads per lookup
//! and times lookups over a real OS pipe round trip to a serving thread.
use super::*;
use super::compact;
use serde_json::json;
use std::io::{Read, Write};

struct Counting<'a> {
    bytes: &'a [u8],
    reads: usize,
    total: usize,
}
impl ReadArtifact for Counting<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_exact(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, CoreError> {
        assert!(length <= diy_ime2_wasm_resource_sdk::MAX_CHUNK_BYTES);
        self.reads += 1;
        self.total += length;
        Ok(self.bytes[offset as usize..offset as usize + length].to_vec())
    }
}

/// One request/response round trip per read over OS pipes, like Worker -> Host.
struct Piped {
    len: u64,
    to_server: std::io::PipeWriter,
    from_server: std::io::PipeReader,
}
impl Piped {
    fn start(bytes: Vec<u8>) -> Self {
        let (mut req_r, req_w) = std::io::pipe().unwrap();
        let (resp_r, mut resp_w) = std::io::pipe().unwrap();
        let len = bytes.len() as u64;
        std::thread::spawn(move || {
            let mut header = [0u8; 12];
            while req_r.read_exact(&mut header).is_ok() {
                let offset = u64::from_le_bytes(header[..8].try_into().unwrap()) as usize;
                let length = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
                let mut frame = Vec::with_capacity(4 + length);
                frame.extend((length as u32).to_le_bytes());
                frame.extend(&bytes[offset..offset + length]);
                if resp_w.write_all(&frame).is_err() {
                    break;
                }
            }
        });
        Self { len, to_server: req_w, from_server: resp_r }
    }
}
impl ReadArtifact for Piped {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_exact(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, CoreError> {
        let mut header = [0u8; 12];
        header[..8].copy_from_slice(&offset.to_le_bytes());
        header[8..].copy_from_slice(&(length as u32).to_le_bytes());
        self.to_server.write_all(&header).unwrap();
        let mut size = [0u8; 4];
        self.from_server.read_exact(&mut size).unwrap();
        let mut out = vec![0; u32::from_le_bytes(size) as usize];
        self.from_server.read_exact(&mut out).unwrap();
        Ok(out)
    }
}

fn rng(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}
fn kana(state: &mut u64, min: usize, max: usize) -> String {
    let n = min + (rng(state) as usize % (max - min + 1));
    (0..n).map(|_| char::from_u32(0x3042 + (rng(state) % 80) as u32).unwrap()).collect()
}
fn kanji(state: &mut u64, min: usize, max: usize) -> String {
    let n = min + (rng(state) as usize % (max - min + 1));
    (0..n).map(|_| char::from_u32(0x4E00 + (rng(state) % 2000) as u32).unwrap()).collect()
}

fn exact_dictionary(groups: usize) -> (Vec<u8>, Vec<String>) {
    let mut state = 0x9E3779B97F4A7C15;
    let mut seen = std::collections::BTreeSet::new();
    let mut source = String::from("reading\tsurface\tweight\n");
    let mut readings = Vec::new();
    while readings.len() < groups {
        let reading = kana(&mut state, 2, 5);
        if !seen.insert(reading.clone()) {
            continue;
        }
        source.push_str(&format!("{reading}\t{}\t{}\n", kanji(&mut state, 1, 3), readings.len()));
        readings.push(reading);
    }
    (prepare(&json!({"path":"dictionary.tsv"}), source.as_bytes()).unwrap(), readings)
}

fn ranked_dictionary(count: usize) -> (Vec<u8>, Vec<String>) {
    let mut state = 0xD1B54A32D192ED03;
    let mut keys = std::collections::BTreeMap::new();
    while keys.len() < count {
        let key = kana(&mut state, 2, 6);
        let utf16: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
        keys.entry(utf16).or_insert(key);
    }
    let mut data = b"DIYSORT2".to_vec();
    data.extend((count as u32).to_le_bytes());
    let mut records = Vec::new();
    let mut offset = 0u32;
    data.extend(offset.to_le_bytes());
    for (utf16, _) in &keys {
        let mut record = utf16.clone();
        let candidates = 1 + rng(&mut state) as usize % 2;
        for _ in 0..candidates {
            record.extend([0, 0]);
            record.extend(kanji(&mut state, 1, 2).encode_utf16().flat_map(u16::to_le_bytes));
        }
        offset += record.len() as u32;
        data.extend(offset.to_le_bytes());
        records.extend(record);
    }
    data.extend(records);
    compact::validate(&data).unwrap();
    (data, keys.into_values().collect())
}

fn text(value: &str) -> OutputValue {
    OutputValue::Data(Arc::new(Packet::new(Candidate::Text { text: value.into(), meta: None })))
}

fn queries(readings: &[String]) -> Vec<String> {
    let mut state = 42;
    (0..2000)
        .map(|i| if i % 5 == 4 { format!("{}ゔ", readings[rng(&mut state) as usize % readings.len()]) } else { readings[rng(&mut state) as usize % readings.len()].clone() })
        .collect()
}

#[test]
#[ignore]
fn measure_reads() {
    let config = json!({"path":"dictionary.tsv"});
    for groups in [8usize, 120, 1000, 10_000] {
        let (bytes, readings) = exact_dictionary(groups);
        let qs = queries(&readings);
        let (mut reads, mut max, mut total) = (0, 0, 0);
        for q in &qs {
            let mut r = Counting { bytes: &bytes, reads: 0, total: 0 };
            lookup(&mut r, &config, &text(q)).unwrap();
            reads += r.reads;
            max = max.max(r.reads);
            total += r.total;
        }
        println!("exact groups={groups:>6} reads avg={:.2} max={max} bytes avg={:.0}", reads as f64 / qs.len() as f64, total as f64 / qs.len() as f64);
        let mut piped = Piped::start(bytes.clone());
        for q in qs.iter().take(200) { lookup(&mut piped, &config, &text(q)).unwrap(); }
        let start = std::time::Instant::now();
        for q in &qs { lookup(&mut piped, &config, &text(q)).unwrap(); }
        println!("exact groups={groups:>6} piped {:.1} us/lookup", start.elapsed().as_secs_f64() * 1e6 / qs.len() as f64);
    }
    for count in [1000usize, 20_000, 175_789] {
        let (bytes, readings) = ranked_dictionary(count);
        let qs = queries(&readings);
        let (mut reads, mut max, mut total) = (0, 0, 0);
        for q in &qs {
            let mut r = Counting { bytes: &bytes, reads: 0, total: 0 };
            compact::lookup(&mut r, &text(q)).unwrap();
            reads += r.reads;
            max = max.max(r.reads);
            total += r.total;
        }
        println!("ranked count={count:>6} size={} reads avg={:.2} max={max} bytes avg={:.0}", bytes.len(), reads as f64 / qs.len() as f64, total as f64 / qs.len() as f64);
        let mut piped = Piped::start(bytes.clone());
        for q in qs.iter().take(200) { compact::lookup(&mut piped, &text(q)).unwrap(); }
        let start = std::time::Instant::now();
        for q in &qs { compact::lookup(&mut piped, &text(q)).unwrap(); }
        println!("ranked count={count:>6} piped {:.1} us/lookup", start.elapsed().as_secs_f64() * 1e6 / qs.len() as f64);
    }
}

#[test]
#[ignore]
fn measure_round_trip_by_reply_size() {
    let bytes = vec![7u8; 64 * 1024];
    let mut piped = Piped::start(bytes);
    for size in [16usize, 4064, 8160, 16352] {
        for _ in 0..500 {
            piped.read_exact(0, size).unwrap();
        }
        let rounds = 5000;
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            piped.read_exact(0, size).unwrap();
        }
        println!("round trip reply={size:>5} bytes {:.1} us", start.elapsed().as_secs_f64() * 1e6 / rounds as f64);
    }
}
