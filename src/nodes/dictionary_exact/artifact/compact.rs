//! Experimental immutable UTF-8 reading index with candidates ordered by rank.
use super::{ReadArtifact, invalid};
use crate::nodes::dictionary_exact::{ExactDictionary, MAX_CODE_POINTS};
use crate::{Candidate, ChoiceOption, Packet, node::CoreError, node::OutputValue};
use std::{cmp::Ordering, collections::BTreeMap, sync::Arc};

pub const FORMAT: &str = "dictionary-ranked-index";
pub const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"DIYSORT1";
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
        if (count == 0) != (payload == 0) || count > payload / 3 {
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
            || end
                .checked_sub(start)
                .is_none_or(|size| !(3..=MAX_RECORD).contains(&size))
            || (index == 0 && start != 0)
            || (index + 1 == self.count && end != self.payload)
        {
            return Err(invalid());
        }
        Ok(self.records + start..self.records + end)
    }
}

fn split_record(bytes: &[u8]) -> Result<(&[u8], &[u8]), CoreError> {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(invalid)?;
    Ok((&bytes[..end], &bytes[end + 1..]))
}

fn text(bytes: &[u8]) -> Result<&str, CoreError> {
    let value = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    if value.is_empty()
        || (value.len() > MAX_CODE_POINTS && value.chars().count() > MAX_CODE_POINTS)
    {
        return Err(invalid());
    }
    Ok(value)
}

fn candidates(bytes: &[u8]) -> impl Iterator<Item = Result<&str, CoreError>> {
    bytes
        .split(|&byte| byte == 0)
        .enumerate()
        .map(|(index, field)| {
            if index >= MAX_OPTIONS {
                return Err(invalid());
            }
            text(field)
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
    let mut previous: Option<&str> = None;
    for index in 0..layout.count {
        let offset = HEADER + index * 4;
        let range = layout.record(&source[offset..offset + 8], index)?;
        let (key, payload) = split_record(&source[range])?;
        let key = text(key)?;
        if previous.is_some_and(|previous| previous >= key) {
            return Err(invalid());
        }
        for candidate in candidates(payload) {
            candidate?;
        }
        previous = Some(key);
    }
    Ok(())
}

pub fn lookup(
    reader: &mut impl ReadArtifact,
    input: &OutputValue,
) -> Result<OutputValue, CoreError> {
    let fallback = ExactDictionary {
        entries: BTreeMap::new(),
    }
    .lookup_output(input)?;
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
    let (mut low, mut high) = (0, layout.count);
    while low < high {
        let index = low + (high - low) / 2;
        let offsets = reader.read_exact((HEADER + index * 4) as u64, 8)?;
        if offsets.len() != 8 {
            return Err(invalid());
        }
        let range = layout.record(&offsets, index)?;
        let record = reader.read_exact(range.start as u64, range.len())?;
        if record.len() != range.len() {
            return Err(invalid());
        }
        let (key, payload) = split_record(&record)?;
        match text(key)?.cmp(query) {
            Ordering::Less => low = index + 1,
            Ordering::Greater => high = index,
            Ordering::Equal => {
                let options = candidates(payload)
                    .enumerate()
                    .map(|(rank, candidate)| {
                        Ok(ChoiceOption {
                            value: Candidate::Text {
                                text: candidate?.into(),
                                meta: None,
                            },
                            score: Some((MAX_OPTIONS - rank) as f64),
                        })
                    })
                    .collect::<Result<Vec<_>, CoreError>>()?;
                return Ok(OutputValue::Data(Arc::new(Packet::new(
                    Candidate::Choice { options },
                ))));
            }
        }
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

    #[test]
    fn validates_order_offsets_and_every_candidate() {
        for malformed in [
            encode(&[b"b\0x", b"a\0y"]),
            encode(&[b"a\0x", b"a\0y"]),
            encode(&[b"a\0x", b"b\0\xff"]),
            encode(&[b"a\0x\0"]),
        ] {
            assert!(validate(&malformed).is_err());
        }
        let mut malformed = encode(&[b"a\0x"]);
        malformed[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(validate(&malformed).is_err());
        assert!(validate(&encode(&[])).is_ok());
    }

    #[test]
    fn returns_all_ranked_candidates_and_preserves_unknown_reading() {
        let surfaces = (0..239).map(|i| format!("候補{i}")).collect::<Vec<_>>();
        let record = format!("よみ\0{}", surfaces.join("\0"));
        let data = encode(&[b"a\0b", record.as_bytes()]);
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
