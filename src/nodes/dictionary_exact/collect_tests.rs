//! `collect_entries` を、行ごとに地図へ挿入する素朴な実装と比べる。
use super::*;

/// 1行ずつ検査して挿入する参照実装。最初に見つかった誤りで止まる。
fn reference(bytes: &[u8]) -> Result<BTreeMap<String, Vec<Entry>>, CoreError> {
    let mut entries: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    scan_tsv(bytes, |reading, surface, score, line_number| {
        let candidates = entries.entry(reading.to_owned()).or_default();
        if let Some(first) = candidates.iter().find(|entry| entry.surface == surface) {
            return Err(format_error(
                line_number,
                "reading/surface",
                &format!("duplicate pair, first occurrence at line {}", first.line),
            ));
        }
        if candidates.len() == MAX_CANDIDATES {
            return Err(limit_error(
                line_number,
                "candidates per reading",
                MAX_CANDIDATES,
            ));
        }
        candidates.push(Entry {
            surface: surface.into(),
            score,
            line: line_number,
        });
        Ok(())
    })?;
    Ok(entries)
}

fn describe(result: Result<BTreeMap<String, Vec<Entry>>, CoreError>) -> String {
    match result {
        Ok(entries) => format!("{entries:?}"),
        Err(error) => format!("{} {}", error.code, error.message),
    }
}

#[test]
fn sorted_collection_matches_row_by_row_insertion() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize % bound
    };
    let readings = ["あ", "い", "あい", "か", "漢", "a"];
    let mut errors = 0;
    for round in 0..400 {
        let mut tsv = String::from("reading\tsurface\tweight\n");
        // 少ない表記の種類で重複を、多い行数で候補数上限を起こす。
        let surfaces = if round % 4 == 3 { 100_000 } else { 12 };
        let rows = [3, 40, 150, 400][round % 4];
        for _ in 0..rows {
            match next(1500) {
                0 => tsv.push_str("壊れた行\n"),
                1 => tsv.push_str("よみ\t表記\tx\n"),
                _ => {
                    let reading = readings[next(readings.len())];
                    tsv.push_str(&format!("{reading}\t表記{}\t{}\n", next(surfaces), next(9)));
                }
            }
        }
        let expected = describe(reference(tsv.as_bytes()));
        errors += usize::from(expected.starts_with("dictionary-"));
        assert_eq!(
            describe(collect_entries(tsv.as_bytes())),
            expected,
            "round {round}"
        );
    }
    assert!(errors > 50 && errors < 380, "errors {errors}");
}
