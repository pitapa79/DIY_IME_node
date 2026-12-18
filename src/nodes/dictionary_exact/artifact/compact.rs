//! Experimental immutable UTF-16LE reading index with candidates ordered by rank.
use super::{ReadArtifact, WINDOW, Windowed, invalid};
use crate::nodes::dictionary_exact::{ExactDictionary, MAX_CODE_POINTS};
use crate::{Candidate, ChoiceOption, Packet, node::CoreError, node::OutputValue};
use std::{cmp::Ordering, collections::BTreeMap, sync::Arc};

pub const FORMAT: &str = "dictionary-ranked-index";
pub const VERSION: u32 = 2;
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"DIYSORT2";
const HEADER: usize = 12;
const MAX_RECORD: usize = 65_536;
const MAX_OPTIONS: usize = 1024;

#[derive(Clone, Copy)]
struct Layout {
    count: usize,
    records: usize,
    payload: usize,
}

fn word(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes.try_into().unwrap()) as usize
}

impl Layout {
    fn parse(header: &[u8], length: u64) -> Result<Self, CoreError> {
        if header.len() != HEADER || &header[..8] != MAGIC || length > MAX_BYTES as u64 {
            return Err(invalid());
        }
        let count = word(&header[8..]);
        if count > MAX_BYTES / 4 {
            return Err(invalid());
        }
        let records = HEADER + (count + 1) * 4;
        let payload = (length as usize).checked_sub(records).ok_or_else(invalid)?;
        if (count == 0) != (payload == 0) || count > payload / 6 {
            return Err(invalid());
        }
        Ok(Self {
            count,
            records,
            payload,
        })
    }

    fn record(self, offsets: &[u8], index: usize) -> Result<std::ops::Range<usize>, CoreError> {
        let start = word(&offsets[..4]);
        let end = word(&offsets[4..]);
        if end > self.payload
            || !start.is_multiple_of(2)
            || !end.is_multiple_of(2)
            || end
                .checked_sub(start)
                .is_none_or(|size| !(6..=MAX_RECORD).contains(&size))
            || (index == 0 && start != 0)
            || (index + 1 == self.count && end != self.payload)
        {
            return Err(invalid());
        }
        Ok(self.records + start..self.records + end)
    }
}

fn split_field(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.chunks_exact(2).position(|unit| unit == [0, 0])? * 2;
    Some((&bytes[..end], &bytes[end + 2..]))
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn characters(bytes: &[u8]) -> impl Iterator<Item = Result<char, CoreError>> {
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    std::char::decode_utf16(units).map(|character| character.map_err(|_| invalid()))
}

fn field(bytes: &[u8]) -> Result<impl Iterator<Item = Result<char, CoreError>>, CoreError> {
    if bytes.is_empty() || bytes.len() > 4 * MAX_CODE_POINTS {
        return Err(invalid());
    }
    Ok(characters(bytes).enumerate().map(|(index, character)| {
        if index >= MAX_CODE_POINTS {
            return Err(invalid());
        }
        character
    }))
}

fn candidates(bytes: &[u8]) -> impl Iterator<Item = Result<&[u8], CoreError>> {
    let mut remaining = Some(bytes);
    std::iter::from_fn(move || {
        let bytes = remaining.take()?;
        if let Some((candidate, rest)) = split_field(bytes) {
            remaining = Some(rest);
            Some(candidate)
        } else {
            Some(bytes)
        }
    })
    .enumerate()
    .map(|(index, candidate)| {
        if index < MAX_OPTIONS {
            Ok(candidate)
        } else {
            Err(invalid())
        }
    })
}

/// Validate the entire captured source before the producer emits any bytes.
#[cfg(any(feature = "dictionary-artifact-producer", test))]
pub fn validate(source: &[u8]) -> Result<(), CoreError> {
    let layout = Layout::parse(
        source.get(..HEADER).ok_or_else(invalid)?,
        source.len() as u64,
    )?;
    if layout.count == 0 && word(&source[HEADER..layout.records]) != 0 {
        return Err(invalid());
    }
    let mut previous: Option<&[u8]> = None;
    for index in 0..layout.count {
        let offset = HEADER + index * 4;
        let range = layout.record(&source[offset..offset + 8], index)?;
        let (key, payload) = split_field(&source[range]).ok_or_else(invalid)?;
        field(key)?.try_for_each(|character| character.map(drop))?;
        if previous.is_some_and(|previous| previous >= key) {
            return Err(invalid());
        }
        for candidate in candidates(payload) {
            field(candidate?)?.try_for_each(|character| character.map(drop))?;
        }
        previous = Some(key);
    }
    Ok(())
}

/// The key and candidates of the record at `index`, validated.
fn probe<R: ReadArtifact>(
    reader: &mut Windowed<'_, R>,
    layout: Layout,
    index: usize,
) -> Result<(Vec<u8>, Vec<u8>), CoreError> {
    let offsets = reader.read_exact((HEADER + index * 4) as u64, 8)?;
    if offsets.len() != 8 {
        return Err(invalid());
    }
    let range = layout.record(&offsets, index)?;
    let record = reader.read_exact(range.start as u64, range.len())?;
    if record.len() != range.len() {
        return Err(invalid());
    }
    let (key, payload) = split_field(&record).ok_or_else(invalid)?;
    Ok((key.to_vec(), payload.to_vec()))
}

fn options(payload: &[u8]) -> Result<OutputValue, CoreError> {
    let options = candidates(payload)
        .enumerate()
        .map(|(rank, candidate)| {
            Ok(ChoiceOption {
                value: Candidate::Text {
                    text: field(candidate?)?.collect::<Result<String, _>>()?,
                    meta: None,
                },
                score: Some((MAX_OPTIONS - rank) as f64),
            })
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(OutputValue::Data(Arc::new(Packet::new(
        Candidate::Choice { options },
    ))))
}

pub fn lookup(
    reader: &mut impl ReadArtifact,
    input: &OutputValue,
) -> Result<OutputValue, CoreError> {
    let fallback = ExactDictionary {
        entries: BTreeMap::new(),
    }
    .lookup_output(input)?;
    let reader = &mut Windowed::new(reader);
    // The header and the first offsets usually arrive in this one read.
    if (HEADER as u64..=MAX_BYTES as u64).contains(&reader.len()) {
        reader.fetch(0, 0, (reader.len() as usize).min(WINDOW))?;
    }
    let header = reader.read_exact(0, HEADER)?;
    let layout = Layout::parse(&header, reader.len())?;
    let OutputValue::Data(packet) = input else {
        return Ok(fallback);
    };
    let Candidate::Text { text: query, .. } = &packet.root else {
        return Err(invalid());
    };
    if query.is_empty() {
        return Ok(fallback);
    }
    let query = utf16(query);
    let (mut low, mut high) = (0, layout.count);
    // Offsets that one window holds, one more than the records they bound.
    const SPAN: usize = WINDOW / 4 - 1;
    while low < high {
        let centre = low + (high - low) / 2;
        // Offsets around the probe, then as many of their records as fit one
        // window. Offsets used only to choose a window are bounds-checked by
        // `fetch` and validated by `record` when a record is used.
        let first = centre
            .saturating_sub(SPAN / 2)
            .clamp(low, high.saturating_sub(SPAN).max(low));
        let last = (first + SPAN).min(high);
        reader.fetch(0, (HEADER + first * 4) as u64, (last - first + 1) * 4)?;
        let offsets = reader.read_exact((HEADER + first * 4) as u64, (last - first + 1) * 4)?;
        if offsets.len() != (last - first + 1) * 4 {
            return Err(invalid());
        }
        let offset = |index: usize| word(&offsets[(index - first) * 4..][..4]);
        let around = offset(centre);
        let start = (first..centre)
            .find(|index| around - offset(*index).min(around) <= WINDOW / 2)
            .unwrap_or(centre);
        let end = (start + 1..=last)
            .take_while(|index| offset(*index).saturating_sub(offset(start)) <= WINDOW)
            .last()
            .unwrap_or(start + 1);
        let (from, to) = (offset(start), offset(end));
        if from < to && to <= layout.payload {
            reader.fetch(1, (layout.records + from) as u64, to - from)?;
        }
        // Compare with the first and last record held; only a query between
        // them is searched in memory.
        let (key, payload) = probe(reader, layout, start)?;
        match key.as_slice().cmp(&query) {
            Ordering::Greater => {
                high = start;
                continue;
            }
            Ordering::Equal => return options(&payload),
            Ordering::Less => {}
        }
        let (key, payload) = probe(reader, layout, end - 1)?;
        match key.as_slice().cmp(&query) {
            Ordering::Less => {
                low = end;
                continue;
            }
            Ordering::Equal => return options(&payload),
            Ordering::Greater => {}
        }
        let (mut inner_low, mut inner_high) = (start + 1, end - 1);
        while inner_low < inner_high {
            let index = inner_low + (inner_high - inner_low) / 2;
            let (key, payload) = probe(reader, layout, index)?;
            match key.as_slice().cmp(&query) {
                Ordering::Less => inner_low = index + 1,
                Ordering::Greater => inner_high = index,
                Ordering::Equal => return options(&payload),
            }
        }
        break;
    }
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slice<'a>(&'a [u8]);
    impl ReadArtifact for Slice<'_> {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_exact(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, CoreError> {
            self.0
                .get(offset as usize..offset as usize + length)
                .map(<[u8]>::to_vec)
                .ok_or_else(invalid)
        }
    }

    fn encode(records: &[&[u8]]) -> Vec<u8> {
        let mut data = MAGIC.to_vec();
        data.extend((records.len() as u32).to_le_bytes());
        let mut offset = 0u32;
        data.extend(offset.to_le_bytes());
        for record in records {
            offset += record.len() as u32;
            data.extend(offset.to_le_bytes());
        }
        data.extend(records.iter().copied().flatten());
        data
    }

    struct Counted<'a>(&'a [u8], Vec<usize>);
    impl ReadArtifact for Counted<'_> {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_exact(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, CoreError> {
            self.1.push(length);
            Slice(self.0).read_exact(offset, length)
        }
    }

    #[test]
    fn window_probes_match_a_reference_at_scale() {
        // Keys of varied length sorted as stored (UTF-16LE bytes), with
        // records of varied size so windows hold different record counts.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut reference = BTreeMap::new();
        while reference.len() < 60_000 {
            let length = 1 + (next() % 6) as usize;
            let key: String = (0..length)
                .map(|_| char::from_u32(0x3041 + (next() % 86) as u32).unwrap())
                .collect();
            let count = 1 + (next() % 4) as usize;
            let candidates: Vec<String> = (0..count)
                .map(|rank| format!("{key}{rank}{}", "語".repeat((next() % 9) as usize)))
                .collect();
            reference.insert(utf16(&key), (key, candidates));
        }
        let records: Vec<Vec<u8>> = reference
            .iter()
            .map(|(key, (_, candidates))| {
                let mut record = key.clone();
                for candidate in candidates {
                    record.extend([0, 0]);
                    record.extend(utf16(candidate));
                }
                record
            })
            .collect();
        let data = encode(&records.iter().map(Vec::as_slice).collect::<Vec<_>>());
        validate(&data).unwrap();
        let input = |reading: &str| {
            OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
                text: reading.into(),
                meta: None,
            })))
        };
        let unknown = |reading: &str| {
            ExactDictionary {
                entries: BTreeMap::new(),
            }
            .lookup_output(&input(reading))
            .unwrap()
        };
        let mut most = 0;
        for (index, (key, candidates)) in reference.values().enumerate() {
            let mut queries = vec![(key.clone(), Some(candidates))];
            if index % 3 == 0 {
                queries.push((format!("{key}ン"), None));
            }
            for (query, expected) in queries {
                let mut reader = Counted(&data, Vec::new());
                let output = lookup(&mut reader, &input(&query)).unwrap();
                match expected {
                    Some(candidates) => {
                        let options = candidates
                            .iter()
                            .enumerate()
                            .map(|(rank, text)| ChoiceOption {
                                value: Candidate::Text {
                                    text: text.clone(),
                                    meta: None,
                                },
                                score: Some((MAX_OPTIONS - rank) as f64),
                            })
                            .collect();
                        assert_eq!(
                            output,
                            OutputValue::Data(Arc::new(Packet::new(Candidate::Choice { options }))),
                            "{query}"
                        );
                    }
                    None => assert_eq!(output, unknown(&query), "{query}"),
                }
                assert!(reader.1.iter().all(|length| *length <= WINDOW));
                most = most.max(reader.1.len());
            }
        }
        // Header, about four steps of an offsets window and a records
        // window, then the last records window. Single probes needed 33.
        assert!(most <= 14, "{most} reads");
    }

    #[test]
    fn windowed_search_keeps_outputs_and_bounds_host_reads() {
        let keys: Vec<_> = (0..5000).map(|i| format!("よみ{i:05}")).collect();
        let records: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| utf16(&format!("{key}\0表記{i}\0別{i}")))
            .collect();
        let data = encode(&records.iter().map(Vec::as_slice).collect::<Vec<_>>());
        validate(&data).unwrap();
        let input = |reading: &str| {
            OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
                text: reading.into(),
                meta: None,
            })))
        };
        let mut most = 0;
        for (i, key) in keys.iter().enumerate() {
            let mut reader = Counted(&data, Vec::new());
            let output = lookup(&mut reader, &input(key)).unwrap();
            let OutputValue::Data(packet) = output else {
                panic!("missing result")
            };
            let Candidate::Choice { options } = &packet.root else {
                panic!("missing candidates")
            };
            let texts: Vec<_> = options
                .iter()
                .map(|option| match &option.value {
                    Candidate::Text { text, .. } => text.as_str(),
                    _ => panic!("not text"),
                })
                .collect();
            assert_eq!(texts, [format!("表記{i}"), format!("別{i}")]);
            assert!(reader.1.iter().all(|length| *length <= WINDOW));
            most = most.max(reader.1.len());
        }
        for missing in ["よみ", "よみ05000", "ん"] {
            let mut reader = Counted(&data, Vec::new());
            let unknown = input(missing);
            assert_eq!(
                lookup(&mut reader, &unknown).unwrap(),
                ExactDictionary {
                    entries: BTreeMap::new()
                }
                .lookup_output(&unknown)
                .unwrap()
            );
        }
        // Header, a few steps of an offsets window and a records window, and
        // the last records window. A plain binary search needed 27.
        assert!(most <= 7, "{most} reads");
    }

    #[test]
    fn validates_order_offsets_and_every_candidate() {
        for malformed in [
            encode(&[&utf16("b\0x"), &utf16("a\0y")]),
            encode(&[&utf16("a\0x"), &utf16("a\0y")]),
            encode(&[b"a\0\0\0\0\xd8"]),
            encode(&[&utf16("a\0x\0")]),
        ] {
            assert!(validate(&malformed).is_err());
        }
        let mut malformed = encode(&[&utf16("a\0x")]);
        malformed[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(validate(&malformed).is_err());
        assert!(validate(&encode(&[])).is_ok());
    }

    #[test]
    fn returns_all_ranked_candidates_and_preserves_unknown_reading() {
        let surfaces = (0..239).map(|i| format!("候補{i}")).collect::<Vec<_>>();
        let record = format!("よみ\0{}", surfaces.join("\0"));
        let data = encode(&[&utf16("a\0𠮷"), &utf16(&record)]);
        validate(&data).unwrap();
        let input = |reading: &str| {
            OutputValue::Data(Arc::new(Packet::new(Candidate::Text {
                text: reading.into(),
                meta: None,
            })))
        };
        let output = lookup(&mut Slice(&data), &input("よみ")).unwrap();
        let OutputValue::Data(packet) = output else {
            panic!("missing result")
        };
        let Candidate::Choice { options } = &packet.root else {
            panic!("missing candidates")
        };
        assert_eq!(options.len(), surfaces.len());
        for (index, (option, expected)) in options.iter().zip(surfaces).enumerate() {
            assert_eq!(
                option.value,
                Candidate::Text {
                    text: expected,
                    meta: None
                }
            );
            assert_eq!(option.score, Some((MAX_OPTIONS - index) as f64));
        }
        let unknown = input("ない");
        assert_eq!(
            lookup(&mut Slice(&data), &unknown).unwrap(),
            ExactDictionary {
                entries: BTreeMap::new()
            }
            .lookup_output(&unknown)
            .unwrap()
        );
    }
}
