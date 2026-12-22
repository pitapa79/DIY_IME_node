//! 接続モデル付き辞書で読みを一文に変換する格子探索（本体 #424、契約は本体
//! docs/cross-dictionary-lattice-contract.md）。索引の形式はこのNode固有。
//!
//! - 語彙（Mozc 形式: reading, lid, rid, cost, surface）と接続費用表、品詞名表から
//!   索引を作る。宣言した単語一覧（reading, surface, weight）だけを格子に混ぜる。
//! - 費用は小さいほど良い。同じ費用なら辞書の宣言順・行番号順。
//! - 出所（辞書の順番・行番号・区間）は候補ごとに返すが、Packet には載せない。
//! - 作成はソースを少しずつ読み、索引を少しずつ書く（ソース全体を持たない）。
//!   探索は索引を範囲読取で読む。読取の回数を抑えるよう、前方一致の範囲を
//!   1文字ずつ狭め、接続費用は行ごとにまとめて読む。
use crate::CoreError;
use std::borrow::Cow;
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};

pub mod config;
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
/// ソースを読む1回の大きさ。SDK の1回の上限（64 KiB）以下。
pub const READ_CHUNK: usize = 32 * 1024;
const MAX_LINE: usize = 4096;
const MAX_SEARCH_STATES: usize = 262_144;
const MAGIC: &[u8; 8] = b"DIYLAT02";
const TRAILER: usize = 80;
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

/// 範囲読取できるバイト列。SDK の Resource と、試験用のスライスが実装する。
pub trait Bytes {
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError>;
}
impl Bytes for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError> {
        let start = usize::try_from(offset).map_err(|_| invalid())?;
        let end = start.checked_add(length).ok_or_else(invalid)?;
        self.get(start..end).map(Cow::Borrowed).ok_or_else(invalid)
    }
}
impl Bytes for Vec<u8> {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError> {
        self.as_slice().read(offset, length)
    }
}

/// 範囲読取を固定長の窓に揃えて覚えておく。1回の変換の中で同じ所を何度も
/// 読む（二分探索の上の方、接続費用の行）ので、Host への読取が約半分になる。
/// 上限を超えたら一番古く使った窓を捨てる。
/// 窓の番号 → （中身, 最後に使った時刻）。
type Windows = HashMap<u64, (std::rc::Rc<[u8]>, u64)>;
pub struct WindowCache<'a> {
    inner: &'a dyn Bytes,
    window: usize,
    max_windows: usize,
    windows: std::cell::RefCell<Windows>,
    clock: std::cell::Cell<u64>,
    fetches: std::cell::Cell<usize>,
}
impl<'a> WindowCache<'a> {
    pub fn new(inner: &'a dyn Bytes, window: usize, max_bytes: usize) -> Self {
        Self {
            inner,
            window,
            max_windows: (max_bytes / window).max(1),
            windows: Default::default(),
            clock: Default::default(),
            fetches: Default::default(),
        }
    }
    /// Host へ読みに行った回数。
    pub fn fetches(&self) -> usize {
        self.fetches.get()
    }
    pub fn retarget(&mut self, inner: &'a dyn Bytes) {
        self.inner = inner;
    }
    fn get(&self, index: u64) -> Result<std::rc::Rc<[u8]>, CoreError> {
        let tick = self.clock.get() + 1;
        self.clock.set(tick);
        let mut windows = self.windows.borrow_mut();
        if let Some(w) = windows.get_mut(&index) {
            w.1 = tick;
            return Ok(w.0.clone());
        }
        if windows.len() >= self.max_windows {
            let oldest = *windows.iter().min_by_key(|(_, w)| w.1).unwrap().0;
            windows.remove(&oldest);
        }
        let start = index * self.window as u64;
        let length = (self.inner.len() - start).min(self.window as u64) as usize;
        let bytes: std::rc::Rc<[u8]> = self.inner.read(start, length)?.into_owned().into();
        self.fetches.set(self.fetches.get() + 1);
        windows.insert(index, (bytes.clone(), tick));
        Ok(bytes)
    }
}
impl Bytes for WindowCache<'_> {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError> {
        let end = offset
            .checked_add(length as u64)
            .filter(|e| *e <= self.len())
            .ok_or_else(invalid)?;
        let w = self.window as u64;
        let mut out = Vec::with_capacity(length);
        let mut at = offset;
        while at < end {
            let bytes = self.get(at / w)?;
            let from = (at % w) as usize;
            let to = ((end - (at - at % w)).min(w)) as usize;
            out.extend_from_slice(bytes.get(from..to).ok_or_else(invalid)?);
            at += (to - from) as u64;
        }
        Ok(Cow::Owned(out))
    }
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
    pub bytes: &'a dyn Bytes,
}

/// ソースを行ごとに読み、同時に SHA-256 を計算する。
struct Lines<'a> {
    source: &'a dyn Bytes,
    offset: u64,
    buffer: Vec<u8>,
    start: usize,
    line: u32,
    hash: sha256::Hasher,
}
impl<'a> Lines<'a> {
    fn new(source: &'a dyn Bytes) -> Self {
        Self {
            source,
            offset: 0,
            buffer: Vec::new(),
            start: 0,
            line: 0,
            hash: sha256::Hasher::new(),
        }
    }
    /// 次の空でない行（行番号、内容）。終わりなら None。
    fn next_line(&mut self) -> Result<Option<(u32, String)>, CoreError> {
        loop {
            if let Some(end) = self.buffer[self.start..].iter().position(|&b| b == b'\n') {
                let raw = &self.buffer[self.start..self.start + end];
                self.start += end + 1;
                self.line += 1;
                let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
                let mut text =
                    std::str::from_utf8(raw).map_err(|_| source_err("source is not UTF-8"))?;
                if self.line == 1 {
                    text = text.strip_prefix('\u{feff}').unwrap_or(text);
                }
                if !text.is_empty() {
                    return Ok(Some((self.line, text.to_string())));
                }
                continue;
            }
            if self.buffer.len() - self.start > MAX_LINE {
                return Err(source_err("line too long"));
            }
            self.buffer.drain(..self.start);
            self.start = 0;
            let rest = self.source.len() - self.offset;
            if rest == 0 {
                if self.buffer.is_empty() {
                    return Ok(None);
                }
                self.buffer.push(b'\n');
                continue;
            }
            let take = rest.min(READ_CHUNK as u64) as usize;
            let part = self.source.read(self.offset, take)?;
            if part.len() != take {
                return Err(source_err("short source read"));
            }
            self.hash.update(&part);
            self.buffer.extend_from_slice(&part);
            self.offset += take as u64;
        }
    }
    fn finish(mut self) -> Result<[u8; 32], CoreError> {
        while self.next_line()?.is_some() {}
        Ok(self.hash.finish())
    }
}

fn number<T: std::str::FromStr>(field: &str) -> Result<T, CoreError> {
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(source_err("invalid number"));
    }
    field.parse().map_err(|_| source_err("number out of range"))
}

/// 語の記録を1つの領域に詰めて持つ（ソースは持たない）。
/// [lid u16][rid u16][cost u16][source u8][line u24][reading len u8][surface len u16][reading][surface]
#[derive(Default)]
struct Arena {
    bytes: Vec<u8>,
    rows: Vec<u32>,
}
const ROW_HEAD: usize = 13;
impl Arena {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        lid: u16,
        rid: u16,
        cost: u16,
        source: u8,
        line: u32,
        reading: &str,
        surface: &str,
    ) -> Result<(), CoreError> {
        if reading.len() > u8::MAX as usize || surface.len() > u16::MAX as usize {
            return Err(source_err("word too long"));
        }
        if line >= 1 << 24 {
            return Err(err("lattice-limit", "too many lines"));
        }
        let at =
            u32::try_from(self.bytes.len()).map_err(|_| err("lattice-limit", "too many words"))?;
        // 倍々に増やすと、移す間に古い領域と新しい領域が並んで Wasm の上限
        // （128 MiB）を超える。最初に見込みで確保し、足りないときも少しずつ増やす。
        let need = ROW_HEAD + reading.len() + surface.len();
        if self.bytes.capacity() - self.bytes.len() < need {
            let more = need.max(self.bytes.capacity() / 16);
            self.bytes
                .try_reserve_exact(more)
                .map_err(|_| err("lattice-limit", "not enough memory for the words"))?;
        }
        if self.rows.capacity() == self.rows.len() {
            let more = (self.rows.capacity() / 16).max(1024);
            self.rows
                .try_reserve_exact(more)
                .map_err(|_| err("lattice-limit", "not enough memory for the words"))?;
        }
        self.rows.push(at);
        for v in [lid, rid, cost] {
            self.bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.bytes.push(source);
        self.bytes.extend_from_slice(&line.to_le_bytes()[..3]);
        self.bytes.push(reading.len() as u8);
        self.bytes
            .extend_from_slice(&(surface.len() as u16).to_le_bytes());
        self.bytes.extend_from_slice(reading.as_bytes());
        self.bytes.extend_from_slice(surface.as_bytes());
        Ok(())
    }
    fn row(&self, at: u32) -> Row<'_> {
        let b = &self.bytes[at as usize..];
        let u = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let (rl, sl) = (b[10] as usize, u(11) as usize);
        Row {
            lid: u(0),
            rid: u(2),
            cost: u(4),
            tag: (u32::from(b[6]) << 24) | u32::from_le_bytes([b[7], b[8], b[9], 0]),
            reading: &b[ROW_HEAD..ROW_HEAD + rl],
            surface: &b[ROW_HEAD + rl..ROW_HEAD + rl + sl],
        }
    }
}
struct Row<'a> {
    lid: u16,
    rid: u16,
    cost: u16,
    tag: u32,
    reading: &'a [u8],
    surface: &'a [u8],
}

/// 全ソースを検査して索引を書き出す。expected_model があれば一致しなければ失敗する。
/// 戻り値はモデル ID。
pub fn build(
    sources: &[Source],
    expected_model: Option<&str>,
    out: &mut dyn std::io::Write,
) -> Result<String, CoreError> {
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
    let mut written = 0u64;
    let mut emit = |bytes: &[u8]| -> Result<(), CoreError> {
        written += bytes.len() as u64;
        out.write_all(bytes)
            .map_err(|_| err("lattice-output", "index output failed"))
    };

    // 1. 接続費用表：そのまま書き出す。
    let mut lines = Lines::new(connection);
    let n: usize = number(
        &lines
            .next_line()?
            .ok_or_else(|| source_err("empty connection"))?
            .1,
    )?;
    if n == 0 || n > MAX_POS {
        return Err(source_err("connection size out of range"));
    }
    let mut values = 0usize;
    let mut row = Vec::with_capacity(n * 2);
    while let Some((_, l)) = lines.next_line()? {
        if values == n * n {
            return Err(source_err("connection has extra values"));
        }
        row.extend_from_slice(&number::<u16>(&l)?.to_le_bytes());
        values += 1;
        if row.len() == n * 2 {
            emit(&row)?;
            row.clear();
        }
    }
    if values != n * n {
        return Err(source_err("connection is incomplete"));
    }
    let connection_hash = lines.finish()?;
    let model = format!("mozc-connection:{}:{n}", sha256::hex(&connection_hash));
    if expected_model.is_some_and(|m| m != model) {
        return Err(err("lattice-model", "connection model does not match"));
    }

    // 2. 品詞名表。
    let mut names: HashMap<String, u16> = HashMap::new();
    let mut lines = Lines::new(pos_names);
    while let Some((_, l)) = lines.next_line()? {
        let (id, name) = l
            .split_once(' ')
            .ok_or_else(|| source_err("invalid pos name line"))?;
        let id: u16 = number(id)?;
        if id as usize >= n || name.is_empty() || names.insert(name.to_string(), id).is_some() {
            return Err(source_err("invalid or duplicate pos name"));
        }
    }
    let unknown = *names
        .get(DEFAULT_LIST_POS)
        .ok_or_else(|| source_err("pos names lack the default noun"))?;

    // 3. 語彙と単語一覧。各ソースの版（SHA-256）も記録する。
    let mut versions = vec![[0u8; 32]; sources.len()];
    let mut arena = Arena::default();
    // Mozc の行は「読み・3つの数・表記」で、索引の行（13 バイト＋読み＋表記）とほぼ
    // 同じ大きさになる。ソースの合計から見込んで先に確保する。
    let text: u64 = sources
        .iter()
        .filter(|s| matches!(s.role, Role::Words | Role::List(_)))
        .map(|s| s.bytes.len())
        .sum();
    let text = usize::try_from(text).map_err(|_| err("lattice-limit", "sources too large"))?;
    arena
        .bytes
        .try_reserve_exact(text + text / 32)
        .and_then(|_| arena.rows.try_reserve_exact(text / 32))
        .map_err(|_| err("lattice-limit", "not enough memory for the words"))?;
    for (index, source) in sources.iter().enumerate() {
        let mut lines = Lines::new(source.bytes);
        if source.role == Role::Words {
            while let Some((line, l)) = lines.next_line()? {
                let f: Vec<&str> = l.split('\t').collect();
                if !(5..=6).contains(&f.len()) || f[0].is_empty() || f[4].is_empty() {
                    return Err(source_err("invalid words line"));
                }
                let (lid, rid): (u16, u16) = (number(f[1])?, number(f[2])?);
                if lid as usize >= n || rid as usize >= n {
                    return Err(err("lattice-model", "pos id outside the connection model"));
                }
                arena.push(lid, rid, number(f[3])?, index as u8, line, f[0], f[4])?;
            }
        }
        versions[index] = lines.finish()?;
    }
    for (index, source) in sources.iter().enumerate() {
        let Role::List(decl) = &source.role else {
            continue;
        };
        let pos = *names
            .get(decl.pos.as_str())
            .ok_or_else(|| err("lattice-config", "unknown list pos name"))?;
        let mut costs: Vec<u16> = arena
            .rows
            .iter()
            .map(|&r| arena.row(r))
            .filter(|r| r.lid == pos && r.rid == pos)
            .map(|r| r.cost)
            .collect();
        if costs.is_empty() {
            return Err(err("lattice-config", "list pos is not used by any word"));
        }
        costs.sort_unstable();
        let median = u32::from(costs[costs.len() / 2]);
        let mut lines = Lines::new(source.bytes);
        match lines.next_line()? {
            Some((_, h)) if h == "reading\tsurface\tweight" => {}
            _ => return Err(source_err("list header must be reading, surface, weight")),
        }
        while let Some((line, l)) = lines.next_line()? {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 3 || f[0].is_empty() || f[1].is_empty() {
                return Err(source_err("invalid list line"));
            }
            let weight: u32 = number(f[2])?;
            let lower = u32::from(decl.bonus)
                .saturating_add(u32::from(decl.per_weight).saturating_mul(weight));
            let cost = median.saturating_sub(lower) as u16;
            arena.push(pos, pos, cost, index as u8, line, f[0], f[1])?;
        }
    }

    // 4. 読みで並べる（安定ソート：同じ読みの中では宣言順・行番号順が残る）。
    let mut rows = std::mem::take(&mut arena.rows);
    rows.sort_by(|&a, &b| arena.row(a).reading.cmp(arena.row(b).reading));
    let (rows_ref, arena_ref) = (&rows, &arena);
    let groups = move || {
        let (rows, arena) = (rows_ref, arena_ref);
        let mut i = 0;
        std::iter::from_fn(move || {
            if i == rows.len() {
                return None;
            }
            let reading = arena.row(rows[i]).reading;
            let j = rows[i..]
                .iter()
                .position(|&r| arena.row(r).reading != reading)
                .map_or(rows.len(), |p| i + p);
            let group = &rows[i..j];
            i = j;
            Some(group)
        })
    };
    // 文字列の並び：各読み、続けてその語の表記。3回とも同じ順で数える。
    let (mut count_readings, mut max_chars) = (0u32, 0usize);
    let mut text_at = 0u32;
    let mut entry_at = 0u32;
    let mut buffer = Vec::with_capacity(READ_CHUNK + 64);
    for group in groups() {
        let first = arena.row(group[0]);
        let count = u16::try_from(group.len())
            .map_err(|_| err("lattice-limit", "too many words for one reading"))?;
        max_chars = max_chars.max(std::str::from_utf8(first.reading).unwrap().chars().count());
        buffer.extend_from_slice(&text_at.to_le_bytes());
        buffer.extend_from_slice(&(first.reading.len() as u16).to_le_bytes());
        buffer.extend_from_slice(&count.to_le_bytes());
        buffer.extend_from_slice(&entry_at.to_le_bytes());
        let bytes = group
            .iter()
            .map(|&r| arena.row(r).surface.len())
            .sum::<usize>()
            + first.reading.len();
        text_at = text_at
            .checked_add(bytes as u32)
            .ok_or_else(|| err("lattice-limit", "index too large"))?;
        entry_at += u32::from(count);
        count_readings += 1;
        if buffer.len() >= READ_CHUNK {
            emit(&buffer)?;
            buffer.clear();
        }
    }
    emit(&buffer)?;
    buffer.clear();
    let mut text_at = 0u32;
    for group in groups() {
        text_at += arena.row(group[0]).reading.len() as u32;
        for &r in group {
            let row = arena.row(r);
            buffer.extend_from_slice(&text_at.to_le_bytes());
            buffer.extend_from_slice(&(row.surface.len() as u16).to_le_bytes());
            buffer.extend_from_slice(&row.lid.to_le_bytes());
            buffer.extend_from_slice(&row.rid.to_le_bytes());
            buffer.extend_from_slice(&row.cost.to_le_bytes());
            buffer.extend_from_slice(&row.tag.to_le_bytes());
            text_at += row.surface.len() as u32;
        }
        if buffer.len() >= READ_CHUNK {
            emit(&buffer)?;
            buffer.clear();
        }
    }
    emit(&buffer)?;
    buffer.clear();
    for group in groups() {
        buffer.extend_from_slice(arena.row(group[0]).reading);
        for &r in group {
            buffer.extend_from_slice(arena.row(r).surface);
        }
        if buffer.len() >= READ_CHUNK {
            emit(&buffer)?;
            buffer.clear();
        }
    }
    emit(&buffer)?;
    for version in &versions {
        emit(version)?;
    }
    let mut trailer = Vec::with_capacity(TRAILER);
    trailer.extend_from_slice(MAGIC);
    for v in [
        n as u32,
        count_readings,
        rows.len() as u32,
        text_at,
        max_chars as u32,
        sources.len() as u32,
    ] {
        trailer.extend_from_slice(&v.to_le_bytes());
    }
    trailer.extend_from_slice(&unknown.to_le_bytes());
    trailer.resize(40, 0);
    trailer.extend_from_slice(&connection_hash);
    trailer.resize(TRAILER, 0);
    emit(&trailer)?;
    Ok(model)
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

type Readings = HashMap<usize, (Vec<u8>, usize, usize)>;

/// 準備済み索引の読取。開くときに全体の大きさを検査する。
pub struct Index<'a> {
    bytes: &'a dyn Bytes,
    n: usize,
    unknown: u16,
    max_chars: usize,
    readings: u64,
    count_readings: usize,
    entries: u64,
    count_entries: usize,
    strings: u64,
    strings_len: u64,
    sources: u64,
    count_sources: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// 索引の中の語の番号。表記は surface で読む。
    pub id: usize,
    pub lid: u16,
    pub rid: u16,
    pub cost: u16,
    pub source: u8,
    pub line: u32,
}

impl<'a> Index<'a> {
    pub fn open(bytes: &'a dyn Bytes) -> Result<Self, CoreError> {
        let total = bytes.len();
        if total < TRAILER as u64 {
            return Err(invalid());
        }
        let t = bytes.read(total - TRAILER as u64, TRAILER)?;
        if &t[..8] != MAGIC {
            return Err(invalid());
        }
        let field = |i: usize| u32_at(&t, 8 + i * 4) as usize;
        let (n, readings, entries, strings, max_chars, sources) =
            (field(0), field(1), field(2), field(3), field(4), field(5));
        let unknown = u16_at(&t, 32);
        if n == 0 || n > MAX_POS || sources == 0 || sources > MAX_SOURCES || unknown as usize >= n {
            return Err(invalid());
        }
        let mut at = 0u64;
        let mut take = |len: u64| {
            let start = at;
            at += len;
            start
        };
        let index = Self {
            bytes,
            n,
            unknown,
            max_chars,
            readings: {
                take((n * n * 2) as u64);
                take((readings * READING) as u64)
            },
            count_readings: readings,
            entries: take((entries * ENTRY) as u64),
            count_entries: entries,
            strings: take(strings as u64),
            strings_len: strings as u64,
            sources: take((sources * 32) as u64),
            count_sources: sources,
        };
        if at + TRAILER as u64 != total {
            return Err(invalid());
        }
        Ok(index)
    }
    pub fn source_version(&self, source: u8) -> Result<Vec<u8>, CoreError> {
        if source as usize >= self.count_sources {
            return Err(invalid());
        }
        Ok(self
            .bytes
            .read(self.sources + u64::from(source) * 32, 32)?
            .into_owned())
    }
    /// 左の語の rid から、各 lid への接続費用（1行まとめて読む）。
    fn connection_row(&self, rid: u16) -> Result<Vec<u16>, CoreError> {
        let row = self
            .bytes
            .read(rid as u64 * self.n as u64 * 2, self.n * 2)?;
        Ok(row
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect())
    }
    fn reading(&self, i: usize) -> Result<(Vec<u8>, usize, usize), CoreError> {
        let r = self
            .bytes
            .read(self.readings + (i * READING) as u64, READING)?;
        let (off, len) = (u64::from(u32_at(&r, 0)), u64::from(u16_at(&r, 4)));
        if off + len > self.strings_len {
            return Err(invalid());
        }
        let text = self
            .bytes
            .read(self.strings + off, len as usize)?
            .into_owned();
        let first = u32_at(&r, 8) as usize;
        let end = first + u16_at(&r, 6) as usize;
        if end > self.count_entries {
            return Err(invalid());
        }
        Ok((text, first, end))
    }
    fn cached<'c>(
        &self,
        cache: &'c mut Readings,
        i: usize,
    ) -> Result<&'c (Vec<u8>, usize, usize), CoreError> {
        Ok(match cache.entry(i) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(self.reading(i)?),
        })
    }
    /// range の中で、読みの先頭が prefix と同じものの範囲。
    fn narrow(
        &self,
        cache: &mut Readings,
        range: std::ops::Range<usize>,
        prefix: &[u8],
    ) -> Result<std::ops::Range<usize>, CoreError> {
        let mut cmp = |i: usize| -> Result<Ordering, CoreError> {
            let (text, _, _) = self.cached(cache, i)?;
            let head = &text[..text.len().min(prefix.len())];
            Ok(head.cmp(prefix))
        };
        let mut bound = |lo: usize, hi: usize, upper: bool| -> Result<usize, CoreError> {
            let (mut lo, mut hi) = (lo, hi);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let o = cmp(mid)?;
                if o == Ordering::Less || (upper && o == Ordering::Equal) {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            Ok(lo)
        };
        let start = bound(range.start, range.end, false)?;
        let end = bound(start, range.end, true)?;
        Ok(start..end)
    }
    fn entry_bytes(&self, i: usize) -> Result<Cow<'_, [u8]>, CoreError> {
        if i >= self.count_entries {
            return Err(invalid());
        }
        self.bytes.read(self.entries + (i * ENTRY) as u64, ENTRY)
    }
    pub fn surface(&self, i: usize) -> Result<String, CoreError> {
        let e = self.entry_bytes(i)?;
        let (off, len) = (u64::from(u32_at(&e, 0)), u64::from(u16_at(&e, 4)));
        if off + len > self.strings_len {
            return Err(invalid());
        }
        String::from_utf8(
            self.bytes
                .read(self.strings + off, len as usize)?
                .into_owned(),
        )
        .map_err(|_| invalid())
    }
    pub fn entry(&self, i: usize) -> Result<Entry, CoreError> {
        let e = self.entry_bytes(i)?;
        self.decode(i, &e)
    }
    fn decode(&self, i: usize, e: &[u8]) -> Result<Entry, CoreError> {
        let (lid, rid) = (u16_at(e, 6), u16_at(e, 8));
        if lid as usize >= self.n || rid as usize >= self.n {
            return Err(invalid());
        }
        let tag = u32_at(e, 12);
        Ok(Entry {
            id: i,
            lid,
            rid,
            cost: u16_at(e, 10),
            source: (tag >> 24) as u8,
            line: tag & 0x00ff_ffff,
        })
    }
    /// 入力の start 文字目から始まり、読みが入力の接頭辞になる語（長さの短い順）。
    fn words_from(
        &self,
        cache: &mut Readings,
        input: &str,
        starts: &[usize],
        start: usize,
    ) -> Result<Vec<(usize, Entry)>, CoreError> {
        let mut out = Vec::new();
        let mut range = 0..self.count_readings;
        let last = (starts.len() - 1).min(start + self.max_chars);
        for end in start + 1..=last {
            let prefix = &input.as_bytes()[starts[start]..starts[end]];
            range = self.narrow(cache, range, prefix)?;
            if range.is_empty() {
                break;
            }
            let (text, first, stop) = self.cached(cache, range.start)?.clone();
            if text == prefix {
                if out.len() + (stop - first) > MAX_WORDS_PER_POSITION {
                    return Err(err("lattice-limit", "too many words at one position"));
                }
                // 同じ読みの語は並んでいるので、1回でまとめて読む。
                let group = self.bytes.read(
                    self.entries + (first * ENTRY) as u64,
                    (stop - first) * ENTRY,
                )?;
                for (k, e) in group.chunks_exact(ENTRY).enumerate() {
                    out.push((end, self.decode(first + k, e)?));
                }
            }
        }
        Ok(out)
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

/// 探索中の補正（本体 #425）。区間（コードポイント位置）と表記ごとに、確定回数・手動の重み・抑制。
/// 本体の「探索用の補正」が集めた値を、ノードの規則（[`BiasScale`]）で費用に直す。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bias {
    words: HashMap<(usize, usize), Vec<BiasWord>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct BiasWord {
    surface: String,
    count: u32,
    weight: i32,
    suppressed: bool,
}
/// 補正を費用に直す規則。費用は小さいほど良い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BiasScale {
    /// 確定1回あたり下げる費用。
    pub per_count: u32,
    /// 確定回数で下げる費用の上限。
    pub max_count: u32,
    /// 手動の重み1あたり下げる費用（負の重みは上げる）。
    pub per_weight: u32,
    /// 辞書の1語ではない読みと表記の組（前に確定した文など）を、区間をまたぐ1語として足すか。
    pub phrases: bool,
    /// 句を入力の一部の区間にも足すか。偽（既定）なら、入力全体と同じ区間の句だけを足す。
    /// 一部にも足すと、短い読みの学習がほかの文に効いて思わぬ候補が上に来た（本体 #425 §8）。
    pub partial_phrases: bool,
}
impl Default for BiasScale {
    fn default() -> Self {
        Self {
            // 評価用の 567 文で、1回の確定で前の確定が1番目に戻る最小に近い値（本体 #425 §8）。
            per_count: 2000,
            max_count: 20_000,
            // 手動の重みは学習より強い（重み 1000 で 30000）。
            per_weight: 30,
            phrases: true,
            partial_phrases: false,
        }
    }
}
impl Bias {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
    fn word(&mut self, start: usize, end: usize, surface: &str) -> &mut BiasWord {
        let list = self.words.entry((start, end)).or_default();
        let at = match list.iter().position(|w| w.surface == surface) {
            Some(at) => at,
            None => {
                list.push(BiasWord {
                    surface: surface.to_owned(),
                    ..BiasWord::default()
                });
                list.len() - 1
            }
        };
        &mut list[at]
    }
    /// 確定回数を足す（同じ区間・表記は大きいほうを使う）。
    pub fn add_count(&mut self, start: usize, end: usize, surface: &str, count: u32) {
        let word = self.word(start, end, surface);
        word.count = word.count.max(count);
    }
    /// 手動の重みを足す（同じ区間・表記は最初の値を使う）。
    pub fn add_weight(&mut self, start: usize, end: usize, surface: &str, weight: i32) {
        let word = self.word(start, end, surface);
        if word.weight == 0 {
            word.weight = weight;
        }
    }
    pub fn add_suppressed(&mut self, start: usize, end: usize, surface: &str) {
        self.word(start, end, surface).suppressed = true;
    }
    fn get(&self, start: usize, end: usize, surface: &str) -> Option<&BiasWord> {
        self.words
            .get(&(start, end))?
            .iter()
            .find(|w| w.surface == surface)
    }
    fn suppressed(&self, start: usize, end: usize, surface: &str) -> bool {
        self.get(start, end, surface).is_some_and(|w| w.suppressed)
    }
}
impl BiasScale {
    /// 費用の変化（負なら優先）。
    fn delta(&self, word: &BiasWord) -> i64 {
        let count =
            (i64::from(word.count) * i64::from(self.per_count)).min(i64::from(self.max_count));
        -count - i64::from(word.weight) * i64::from(self.per_weight)
    }
}
fn adjusted(cost: u32, delta: i64) -> u32 {
    (i64::from(cost) + delta).clamp(0, i64::from(u32::MAX / 4)) as u32
}

struct Lattice {
    start: usize,
    end: usize,
    lid: u16,
    rid: u16,
    cost: u32,
    entry: Option<Entry>,
    /// 補正で足した句の表記。
    phrase: Option<String>,
}

/// 読みを最大 max 文の候補に変換する。費用の小さい順で、表記が同じものは除く。
pub fn convert(index: &Index, input: &str, max: usize) -> Result<Vec<Candidate>, CoreError> {
    convert_with(index, input, max, &Bias::default(), BiasScale::default())
}

/// 補正を使って変換する。抑制した語は格子に入れず、補正のある語は費用を変え、
/// 辞書の1語ではない組は（`scale.phrases` のとき）区間をまたぐ語として足す。
/// 補正が空なら [`convert`] と同じ結果になる。
pub fn convert_with(
    index: &Index,
    input: &str,
    max: usize,
    bias: &Bias,
    scale: BiasScale,
) -> Result<Vec<Candidate>, CoreError> {
    let mut starts: Vec<usize> = input.char_indices().map(|c| c.0).collect();
    let len = starts.len();
    if len == 0 || len > MAX_INPUT_CHARS {
        return Err(err("lattice-limit", "input must be 1 to 64 characters"));
    }
    starts.push(input.len());
    let mut cache = Readings::new();
    let mut rows: HashMap<u16, Vec<u16>> = HashMap::new();
    let mut connection = |rid: u16, lid: u16| -> Result<u32, CoreError> {
        let row = match rows.entry(rid) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(index.connection_row(rid)?),
        };
        Ok(u32::from(row[lid as usize]))
    };
    let mut nodes = vec![Lattice {
        start: 0,
        end: 0,
        lid: 0,
        rid: 0,
        cost: 0,
        entry: None,
        phrase: None,
    }];
    // 辞書にある（区間、表記）。補正のある区間だけ表記を読む。
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    for i in 0..len {
        for (end, entry) in index.words_from(&mut cache, input, &starts, i)? {
            let mut cost = u32::from(entry.cost);
            if bias.words.contains_key(&(i, end)) {
                let surface = index.surface(entry.id)?;
                if bias.suppressed(i, end, &surface) {
                    continue;
                }
                if let Some(word) = bias.get(i, end, &surface) {
                    cost = adjusted(cost, scale.delta(word));
                }
                found.push((i, end, surface));
            }
            nodes.push(Lattice {
                start: i,
                end,
                lid: entry.lid,
                rid: entry.rid,
                cost,
                entry: Some(entry),
                phrase: None,
            });
        }
        let u = index.unknown;
        let surface = &input[starts[i]..starts[i + 1]];
        if !bias.suppressed(i, i + 1, surface) {
            nodes.push(Lattice {
                start: i,
                end: i + 1,
                lid: u,
                rid: u,
                cost: UNKNOWN_COST,
                entry: None,
                phrase: None,
            });
        }
        if nodes.len() > MAX_LATTICE_NODES {
            return Err(err("lattice-limit", "lattice exceeds node limit"));
        }
    }
    let (mut best, mut ending) = forward(&nodes, len, &mut connection)?;
    if scale.phrases && !bias.is_empty() {
        // 句の費用：その区間の最良の費用（前向きの最良の差）から補正を引く。
        let reach: Vec<u32> = (0..=len)
            .map(|k| ending[k].iter().map(|&n| best[n]).min().unwrap_or(u32::MAX))
            .collect();
        let mut added = false;
        let mut spans: Vec<_> = bias.words.iter().collect();
        spans.sort_by_key(|((s, e), _)| (*s, *e));
        for (&(start, end), words) in spans {
            if end > len
                || start >= end
                || (!scale.partial_phrases && (start, end) != (0, len))
                || reach[start] == u32::MAX
                || reach[end] == u32::MAX
            {
                continue;
            }
            for word in words {
                let delta = scale.delta(word);
                if word.suppressed
                    || delta >= 0
                    || word.surface.is_empty()
                    || found
                        .iter()
                        .any(|(s, e, t)| (*s, *e) == (start, end) && *t == word.surface)
                {
                    continue;
                }
                if nodes.len() >= MAX_LATTICE_NODES {
                    return Err(err("lattice-limit", "lattice exceeds node limit"));
                }
                let base = reach[end].saturating_sub(reach[start]);
                nodes.push(Lattice {
                    start,
                    end,
                    lid: index.unknown,
                    rid: index.unknown,
                    cost: adjusted(base, delta),
                    entry: None,
                    phrase: Some(word.surface.clone()),
                });
                added = true;
            }
        }
        if added {
            // 句を足した位置の順に並べ直して、前向きの最良を求め直す。
            nodes[1..].sort_by_key(|n| n.start);
            (best, ending) = forward(&nodes, len, &mut connection)?;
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
        if best[n] == u32::MAX {
            continue;
        }
        let rest = connection(nodes[n].rid, 0)?;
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
                    surface: match (&n.entry, &n.phrase) {
                        (Some(e), _) => index.surface(e.id)?,
                        (None, Some(phrase)) => phrase.clone(),
                        (None, None) => input[starts[n.start]..starts[n.end]].to_string(),
                    },
                    source: n.entry.as_ref().map(|e| (e.source, e.line)),
                });
                cur = states[c].next;
            }
            let text: String = segments.iter().map(|s| s.surface.as_str()).collect();
            // 入力全体を抑制した表記は、語の組み合わせでできても出さない。
            if !out.iter().any(|c| c.text == text) && !bias.suppressed(0, len, &text) {
                out.push(Candidate {
                    text,
                    cost: total,
                    segments,
                });
            }
            continue;
        }
        let (start, lid, cost) = (nodes[node].start, nodes[node].lid, nodes[node].cost);
        for &p in &ending[start] {
            if states.len() >= MAX_SEARCH_STATES {
                break;
            }
            if best[p] == u32::MAX {
                continue;
            }
            let rest = states[s].rest + cost + connection(nodes[p].rid, lid)?;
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

/// 前向きの最良費用。`nodes` は先頭が文頭で、残りは始まりの位置の順。
type Forward = (Vec<u32>, Vec<Vec<usize>>);
fn forward(
    nodes: &[Lattice],
    len: usize,
    connection: &mut impl FnMut(u16, u16) -> Result<u32, CoreError>,
) -> Result<Forward, CoreError> {
    let mut best = vec![0u32];
    let mut ending: Vec<Vec<usize>> = vec![Vec::new(); len + 1];
    ending[0].push(0);
    for (id, node) in nodes.iter().enumerate().skip(1) {
        let mut total = u32::MAX;
        for &p in &ending[node.start] {
            if best[p] != u32::MAX {
                total = total.min(best[p] + connection(nodes[p].rid, node.lid)?);
            }
        }
        best.push(if total == u32::MAX {
            u32::MAX
        } else {
            total + node.cost
        });
        ending[node.end].push(id);
    }
    Ok((best, ending))
}

#[cfg(test)]
mod tests;
