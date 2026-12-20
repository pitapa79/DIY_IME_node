//! 接続モデル付き辞書で読みを一文に変換する格子探索（本体 #424、契約は本体
//! docs/cross-dictionary-lattice-contract.md）。索引の形式はこのNode固有。
//!
//! - 語彙（Mozc 形式: reading, lid, rid, cost, surface）と接続費用表、品詞名表から
//!   索引を作る。宣言した単語一覧（reading, surface, weight）だけを格子に混ぜる。
//! - 費用は小さいほど良い。同じ費用なら辞書の宣言順・行番号順。
//! - 出所（辞書の順番・行番号・区間）は候補ごとに返すが、Packet には載せない。
use crate::CoreError;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

pub mod sha256;

pub const FORMAT: &str = "dictionary-lattice-index";
pub const VERSION: u32 = 1;
pub const MAX_SOURCES: usize = 16;
pub const MAX_POS: usize = 4096;
pub const MAX_INPUT_CHARS: usize = 64;
/// 1位置から始まる語の上限。超えたら黙って減らさず失敗する。
pub const MAX_WORDS_PER_POSITION: usize = 4096;
pub const MAX_LATTICE_NODES: usize = 65_536;
pub const MAX_CANDIDATES: usize = 16;
pub const UNKNOWN_COST: u32 = 20_000;
pub const DEFAULT_LIST_POS: &str = "名詞,一般,*,*,*,*,*";
/// 単語一覧の語を、その品詞の語の費用の中央値からどれだけ優先するか。
pub const DEFAULT_LIST_BONUS: u16 = 500;
const MAX_SEARCH_STATES: usize = 262_144;
const MAGIC: &[u8; 8] = b"DIYLAT01";
const HEADER: usize = 80;
const READING: usize = 12;
const ENTRY: usize = 16;

fn err(code: &str, message: &str) -> CoreError {
    CoreError::new(code, message)
}
fn source_err(message: &str) -> CoreError {
    err("lattice-source", message)
}
fn invalid() -> CoreError {
    err("lattice-not-prepared", "invalid prepared lattice index")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListDecl {
    /// id.def の品詞名。既定は「名詞,一般」。
    pub pos: String,
    pub bonus: u16,
    /// 重み1あたり費用を下げる量。0 なら重みを使わない。
    pub per_weight: u16,
}
impl Default for ListDecl {
    fn default() -> Self {
        Self {
            pos: DEFAULT_LIST_POS.into(),
            bonus: DEFAULT_LIST_BONUS,
            per_weight: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Words,
    Connection,
    PosNames,
    List(ListDecl),
}
pub struct Source<'a> {
    pub role: Role,
    pub bytes: &'a [u8],
}

struct Row {
    source: u8,
    line: u32,
    reading: (usize, usize),
    surface: (usize, usize),
    lid: u16,
    rid: u16,
    cost: u16,
}

fn text(bytes: &[u8]) -> Result<&str, CoreError> {
    let text = std::str::from_utf8(bytes).map_err(|_| source_err("source is not UTF-8"))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}
fn number<T: std::str::FromStr>(field: &str) -> Result<T, CoreError> {
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(source_err("invalid number"));
    }
    field.parse().map_err(|_| source_err("number out of range"))
}
fn lines(text: &str) -> impl Iterator<Item = (u32, &str)> {
    text.split('\n')
        .enumerate()
        .map(|(i, l)| (i as u32 + 1, l.strip_suffix('\r').unwrap_or(l)))
        .filter(|(_, l)| !l.is_empty())
}
fn offset(base: &str, part: &str) -> (usize, usize) {
    let start = part.as_ptr() as usize - base.as_ptr() as usize;
    (start, start + part.len())
}

/// 接続費用表のモデル ID。語彙はこれに結び付けて検査する。
pub fn model_id(connection: &[u8]) -> Result<String, CoreError> {
    let (n, _) = parse_connection(connection)?;
    Ok(format!(
        "mozc-connection:{}:{n}",
        sha256::hex(&sha256::digest(connection))
    ))
}

fn parse_connection(bytes: &[u8]) -> Result<(usize, Vec<u16>), CoreError> {
    let text = text(bytes)?;
    let mut values = lines(text).map(|(_, l)| l);
    let n: usize = number(
        values
            .next()
            .ok_or_else(|| source_err("empty connection"))?,
    )?;
    if n == 0 || n > MAX_POS {
        return Err(source_err("connection size out of range"));
    }
    let mut matrix = Vec::with_capacity(n * n);
    for value in values {
        if matrix.len() == n * n {
            return Err(source_err("connection has extra values"));
        }
        matrix.push(number::<u16>(value)?);
    }
    if matrix.len() != n * n {
        return Err(source_err("connection is incomplete"));
    }
    Ok((n, matrix))
}

fn parse_pos_names(bytes: &[u8], n: usize) -> Result<HashMap<&str, u16>, CoreError> {
    let mut names = HashMap::new();
    for (_, line) in lines(text(bytes)?) {
        let (id, name) = line
            .split_once(' ')
            .ok_or_else(|| source_err("invalid pos name line"))?;
        let id: u16 = number(id)?;
        if id as usize >= n || name.is_empty() || names.insert(name, id).is_some() {
            return Err(source_err("invalid or duplicate pos name"));
        }
    }
    Ok(names)
}

/// 全ソースを検査して索引を作る。expected_model があれば一致しなければ失敗する。
pub fn build(sources: &[Source], expected_model: Option<&str>) -> Result<Vec<u8>, CoreError> {
    if sources.is_empty() || sources.len() > MAX_SOURCES {
        return Err(err("lattice-config", "1 to 16 sources are required"));
    }
    let one = |role: &Role| {
        let found: Vec<_> = sources.iter().filter(|s| &s.role == role).collect();
        match found.as_slice() {
            [s] => Ok(s.bytes),
            _ => Err(err(
                "lattice-config",
                "exactly one connection and one pos names source are required",
            )),
        }
    };
    let connection = one(&Role::Connection)?;
    let pos_names = one(&Role::PosNames)?;
    if !sources.iter().any(|s| s.role == Role::Words) {
        return Err(err("lattice-config", "a words source is required"));
    }
    let model = model_id(connection)?;
    if expected_model.is_some_and(|m| m != model) {
        return Err(err("lattice-model", "connection model does not match"));
    }
    let (n, matrix) = parse_connection(connection)?;
    let names = parse_pos_names(pos_names, n)?;
    let unknown = *names
        .get(DEFAULT_LIST_POS)
        .ok_or_else(|| source_err("pos names lack the default noun"))?;

    let texts: Vec<&str> = sources
        .iter()
        .map(|s| text(s.bytes))
        .collect::<Result<_, _>>()?;
    let mut rows = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        if source.role != Role::Words {
            continue;
        }
        for (line, l) in lines(texts[index]) {
            let f: Vec<&str> = l.split('\t').collect();
            if !(5..=6).contains(&f.len()) || f[0].is_empty() || f[4].is_empty() {
                return Err(source_err("invalid words line"));
            }
            let (lid, rid): (u16, u16) = (number(f[1])?, number(f[2])?);
            if lid as usize >= n || rid as usize >= n {
                return Err(err("lattice-model", "pos id outside the connection model"));
            }
            rows.push(Row {
                source: index as u8,
                line,
                reading: offset(texts[index], f[0]),
                surface: offset(texts[index], f[4]),
                lid,
                rid,
                cost: number(f[3])?,
            });
        }
    }
    for (index, source) in sources.iter().enumerate() {
        let Role::List(decl) = &source.role else {
            continue;
        };
        let pos = *names
            .get(decl.pos.as_str())
            .ok_or_else(|| err("lattice-config", "unknown list pos name"))?;
        let mut costs: Vec<u16> = rows
            .iter()
            .filter(|r| r.lid == pos && r.rid == pos)
            .map(|r| r.cost)
            .collect();
        if costs.is_empty() {
            return Err(err("lattice-config", "list pos is not used by any word"));
        }
        costs.sort_unstable();
        let median = u32::from(costs[costs.len() / 2]);
        let mut seen_header = false;
        for (line, l) in lines(texts[index]) {
            if !seen_header {
                if l != "reading\tsurface\tweight" {
                    return Err(source_err("list header must be reading, surface, weight"));
                }
                seen_header = true;
                continue;
            }
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 3 || f[0].is_empty() || f[1].is_empty() {
                return Err(source_err("invalid list line"));
            }
            let weight: u32 = number(f[2])?;
            let lower = u32::from(decl.bonus)
                .saturating_add(u32::from(decl.per_weight).saturating_mul(weight));
            rows.push(Row {
                source: index as u8,
                line,
                reading: offset(texts[index], f[0]),
                surface: offset(texts[index], f[1]),
                lid: pos,
                rid: pos,
                cost: median.saturating_sub(lower) as u16,
            });
        }
    }
    let slice =
        |r: &Row, (a, b): (usize, usize)| -> &[u8] { &texts[r.source as usize].as_bytes()[a..b] };
    // 安定ソート：同じ読みの中では宣言順・行番号順が残る。
    rows.sort_by(|a, b| slice(a, a.reading).cmp(slice(b, b.reading)));

    let mut strings: Vec<u8> = Vec::new();
    let mut interned: HashMap<&[u8], u32> = HashMap::new();
    let mut readings: Vec<u8> = Vec::new();
    let mut entries: Vec<u8> = Vec::with_capacity(rows.len() * ENTRY);
    let (mut count_readings, mut max_chars) = (0u32, 0usize);
    let mut i = 0;
    while i < rows.len() {
        let reading = slice(&rows[i], rows[i].reading);
        let mut j = i;
        while j < rows.len() && slice(&rows[j], rows[j].reading) == reading {
            j += 1;
        }
        let count = u16::try_from(j - i)
            .map_err(|_| err("lattice-limit", "too many words for one reading"))?;
        max_chars = max_chars.max(std::str::from_utf8(reading).unwrap().chars().count());
        let off = intern(&mut interned, &mut strings, reading)?;
        readings.extend_from_slice(&off.to_le_bytes());
        readings.extend_from_slice(&(reading.len() as u16).to_le_bytes());
        readings.extend_from_slice(&count.to_le_bytes());
        readings.extend_from_slice(&(i as u32).to_le_bytes());
        for r in &rows[i..j] {
            let surface = slice(r, r.surface);
            if reading.len() > u16::MAX as usize
                || surface.len() > u16::MAX as usize
                || r.line >= 1 << 24
            {
                return Err(err("lattice-limit", "word too long or too many lines"));
            }
            entries.extend_from_slice(&intern(&mut interned, &mut strings, surface)?.to_le_bytes());
            entries.extend_from_slice(&(surface.len() as u16).to_le_bytes());
            entries.extend_from_slice(&r.lid.to_le_bytes());
            entries.extend_from_slice(&r.rid.to_le_bytes());
            entries.extend_from_slice(&r.cost.to_le_bytes());
            entries.extend_from_slice(&((u32::from(r.source) << 24) | r.line).to_le_bytes());
        }
        count_readings += 1;
        i = j;
    }
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    for v in [
        n as u32,
        count_readings,
        rows.len() as u32,
        strings.len() as u32,
        max_chars as u32,
        sources.len() as u32,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&unknown.to_le_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&sha256::digest(connection));
    out.resize(HEADER, 0);
    for source in sources {
        out.extend_from_slice(&sha256::digest(source.bytes));
    }
    for v in matrix {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&readings);
    out.extend_from_slice(&entries);
    out.extend_from_slice(&strings);
    Ok(out)
}

fn intern<'s>(
    interned: &mut HashMap<&'s [u8], u32>,
    strings: &mut Vec<u8>,
    bytes: &'s [u8],
) -> Result<u32, CoreError> {
    if let Some(&o) = interned.get(bytes) {
        return Ok(o);
    }
    let o = u32::try_from(strings.len()).map_err(|_| err("lattice-limit", "index too large"))?;
    strings.extend_from_slice(bytes);
    interned.insert(bytes, o);
    Ok(o)
}

/// 準備済み索引の読取用のビュー。開くときに全体の大きさを検査する。
pub struct Index<'a> {
    n: usize,
    unknown: u16,
    max_chars: usize,
    sources: &'a [u8],
    matrix: &'a [u8],
    readings: &'a [u8],
    entries: &'a [u8],
    strings: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub surface: &'a str,
    pub lid: u16,
    pub rid: u16,
    pub cost: u16,
    pub source: u8,
    pub line: u32,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl<'a> Index<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, CoreError> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return Err(invalid());
        }
        let field = |i: usize| u32_at(bytes, 8 + i * 4) as usize;
        let (n, readings, entries, strings, max_chars, sources) =
            (field(0), field(1), field(2), field(3), field(4), field(5));
        if n == 0 || n > MAX_POS || sources == 0 || sources > MAX_SOURCES {
            return Err(invalid());
        }
        let mut at = HEADER;
        let mut take = |len: usize| -> Result<&'a [u8], CoreError> {
            let end = at
                .checked_add(len)
                .filter(|e| *e <= bytes.len())
                .ok_or_else(invalid)?;
            let part = &bytes[at..end];
            at = end;
            Ok(part)
        };
        let index = Self {
            n,
            unknown: u16_at(bytes, 32),
            max_chars,
            sources: take(sources * 32)?,
            matrix: take(n * n * 2)?,
            readings: take(readings * READING)?,
            entries: take(entries * ENTRY)?,
            strings: take(strings)?,
        };
        if at != bytes.len() || index.unknown as usize >= n {
            return Err(invalid());
        }
        Ok(index)
    }
    pub fn source_version(&self, source: u8) -> Option<&'a [u8]> {
        self.sources
            .get(source as usize * 32..source as usize * 32 + 32)
    }
    fn connection(&self, rid: u16, lid: u16) -> u32 {
        u32::from(u16_at(
            self.matrix,
            (rid as usize * self.n + lid as usize) * 2,
        ))
    }
    fn string(&self, off: u32, len: u16) -> Result<&'a [u8], CoreError> {
        let (a, b) = (off as usize, off as usize + len as usize);
        self.strings.get(a..b).ok_or_else(invalid)
    }
    /// 読みと完全に一致する語の範囲。
    pub fn lookup(&self, reading: &[u8]) -> Result<std::ops::Range<usize>, CoreError> {
        let (mut lo, mut hi) = (0, self.readings.len() / READING);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let r = mid * READING;
            let key = self.string(u32_at(self.readings, r), u16_at(self.readings, r + 4))?;
            match key.cmp(reading) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let first = u32_at(self.readings, r + 8) as usize;
                    let end = first + u16_at(self.readings, r + 6) as usize;
                    if end > self.entries.len() / ENTRY {
                        return Err(invalid());
                    }
                    return Ok(first..end);
                }
            }
        }
        Ok(0..0)
    }
    pub fn entry(&self, i: usize) -> Result<Entry<'a>, CoreError> {
        let e = self
            .entries
            .get(i * ENTRY..i * ENTRY + ENTRY)
            .ok_or_else(invalid)?;
        let (lid, rid) = (u16_at(e, 6), u16_at(e, 8));
        if lid as usize >= self.n || rid as usize >= self.n {
            return Err(invalid());
        }
        let surface =
            std::str::from_utf8(self.string(u32_at(e, 0), u16_at(e, 4))?).map_err(|_| invalid())?;
        let tag = u32_at(e, 12);
        Ok(Entry {
            surface,
            lid,
            rid,
            cost: u16_at(e, 10),
            source: (tag >> 24) as u8,
            line: tag & 0x00ff_ffff,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// 入力の読みの区間（コードポイント単位）。
    pub start: usize,
    pub end: usize,
    pub surface: String,
    /// （辞書の順番, 行番号）。未登録語は None。
    pub source: Option<(u8, u32)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub cost: u32,
    pub segments: Vec<Segment>,
}

struct Lattice<'a> {
    start: usize,
    end: usize,
    lid: u16,
    rid: u16,
    cost: u32,
    entry: Option<Entry<'a>>,
}

/// 読みを最大 max 文の候補に変換する。費用の小さい順で、表記が同じものは除く。
pub fn convert(index: &Index, input: &str, max: usize) -> Result<Vec<Candidate>, CoreError> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let len = chars.len();
    if len == 0 || len > MAX_INPUT_CHARS {
        return Err(err("lattice-limit", "input must be 1 to 64 characters"));
    }
    let byte = |i: usize| chars.get(i).map_or(input.len(), |c| c.0);
    let mut nodes = vec![Lattice {
        start: 0,
        end: 0,
        lid: 0,
        rid: 0,
        cost: 0,
        entry: None,
    }];
    let mut best = vec![0u32];
    let mut ending: Vec<Vec<usize>> = vec![Vec::new(); len + 1];
    ending[0].push(0);
    for i in 0..len {
        if ending[i].is_empty() {
            continue;
        }
        let mut words = 0;
        for l in 1..=index.max_chars.min(len - i) {
            for e in index.lookup(&input.as_bytes()[byte(i)..byte(i + l)])? {
                words += 1;
                if words > MAX_WORDS_PER_POSITION {
                    return Err(err("lattice-limit", "too many words at one position"));
                }
                let entry = index.entry(e)?;
                nodes.push(Lattice {
                    start: i,
                    end: i + l,
                    lid: entry.lid,
                    rid: entry.rid,
                    cost: u32::from(entry.cost),
                    entry: Some(entry),
                });
            }
        }
        let u = index.unknown;
        nodes.push(Lattice {
            start: i,
            end: i + 1,
            lid: u,
            rid: u,
            cost: UNKNOWN_COST,
            entry: None,
        });
        if nodes.len() > MAX_LATTICE_NODES {
            return Err(err("lattice-limit", "lattice exceeds node limit"));
        }
        for id in best.len()..nodes.len() {
            let node = &nodes[id];
            let total = ending[i]
                .iter()
                .map(|&p| best[p] + index.connection(nodes[p].rid, node.lid))
                .min()
                .unwrap();
            best.push(total + node.cost);
            ending[node.end].push(id);
        }
    }
    // 後ろから A*：前向きの最良費用が正確な見積りなので、取り出す順が費用の順になる。
    struct State {
        node: usize,
        rest: u32,
        next: Option<usize>,
    }
    let mut states: Vec<State> = Vec::new();
    let mut heap = BinaryHeap::new();
    for &n in &ending[len] {
        let rest = index.connection(nodes[n].rid, 0);
        states.push(State {
            node: n,
            rest,
            next: None,
        });
        heap.push((Reverse(best[n] + rest), Reverse(states.len() - 1)));
    }
    let mut out: Vec<Candidate> = Vec::new();
    while let Some((Reverse(total), Reverse(s))) = heap.pop() {
        if out.len() >= max.min(MAX_CANDIDATES) {
            break;
        }
        let node = states[s].node;
        if node == 0 {
            let mut segments = Vec::new();
            let mut cur = states[s].next;
            while let Some(c) = cur {
                let n = &nodes[states[c].node];
                segments.push(Segment {
                    start: n.start,
                    end: n.end,
                    surface: n.entry.map_or_else(
                        || input[byte(n.start)..byte(n.end)].to_string(),
                        |e| e.surface.to_string(),
                    ),
                    source: n.entry.map(|e| (e.source, e.line)),
                });
                cur = states[c].next;
            }
            let text: String = segments.iter().map(|s| s.surface.as_str()).collect();
            if !out.iter().any(|c| c.text == text) {
                out.push(Candidate {
                    text,
                    cost: total,
                    segments,
                });
            }
            continue;
        }
        let n = &nodes[node];
        for &p in &ending[n.start] {
            if states.len() >= MAX_SEARCH_STATES {
                break;
            }
            let rest = states[s].rest + n.cost + index.connection(nodes[p].rid, n.lid);
            states.push(State {
                node: p,
                rest,
                next: Some(s),
            });
            heap.push((Reverse(best[p] + rest), Reverse(states.len() - 1)));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
