use super::*;

const POS: &str = "0 BOS/EOS,*,*,*,*,*,*\n1 名詞,一般,*,*,*,*,*\n2 助詞,格助詞,一般,*,*,*,を\n3 動詞,自立,*,*,五段・ワ行促音便,基本形,使う\n";
const WORDS: &str = "まほう\t1\t1\t3000\t魔法\nけん\t1\t1\t3000\t剣\nけん\t1\t1\t2800\t県\nを\t2\t2\t100\tを\nつかう\t3\t3\t2000\t使う\n";
const LIST: &str = "reading\tsurface\tweight\nまほうけん\t魔法剣\t0\n";

fn connection() -> Vec<u8> {
    // 行 = 左の rid、列 = 右の lid。
    let m = [
        [0, 100, 2000, 500],
        [100, 300, 50, 2000],
        [2000, 2000, 2000, 50],
        [0, 2000, 2000, 2000],
    ];
    let mut s = String::from("4\n");
    for row in m {
        for v in row {
            s.push_str(&format!("{v}\n"));
        }
    }
    s.into_bytes()
}
fn v(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}
fn src(role: Role, bytes: &Vec<u8>) -> Source<'_> {
    Source { role, bytes }
}
fn build_vec(sources: &[Source], model: Option<&str>) -> Result<Vec<u8>, CoreError> {
    let mut out = Vec::new();
    build(sources, model, &mut out)?;
    Ok(out)
}

fn index(list: bool) -> Vec<u8> {
    let (w, c, p, l) = (v(WORDS), connection(), v(POS), v(LIST));
    let mut sources = vec![
        src(Role::Words, &w),
        src(Role::Connection, &c),
        src(Role::PosNames, &p),
    ];
    if list {
        sources.push(src(Role::List(ListDecl::default()), &l));
    }
    build_vec(&sources, None).unwrap()
}

#[test]
fn a_declared_list_word_joins_general_words_in_one_sentence() {
    let bytes = index(true);
    let index = Index::open(&bytes).unwrap();
    let out = convert(&index, "まほうけんをつかう", 16).unwrap();
    assert_eq!(out[0].text, "魔法剣を使う");
    assert_eq!(out[0].cost, 100 + 2500 + 50 + 100 + 50 + 2000);
    let first = &out[0].segments[0];
    assert_eq!((first.start, first.end, first.source), (0, 5, Some((3, 2))));
    assert_eq!(out[0].segments[2].source, Some((0, 5)));
    assert!(out.iter().any(|c| c.text == "魔法県を使う"));
    assert!(out.windows(2).all(|w| w[0].cost <= w[1].cost));
    let mut texts: Vec<_> = out.iter().map(|c| &c.text).collect();
    texts.dedup();
    assert_eq!(texts.len(), out.len());
    assert_eq!(
        index.source_version(3).unwrap(),
        sha256::digest(LIST.as_bytes())
    );
}

#[test]
fn without_a_declaration_the_list_never_enters_the_lattice() {
    let bytes = index(false);
    let out = convert(&Index::open(&bytes).unwrap(), "まほうけんをつかう", 16).unwrap();
    assert_eq!(out[0].text, "魔法県を使う");
    // 「魔法」+「剣」の2語にはなり得るが、1語の「魔法剣」は入らない。
    assert!(
        out.iter()
            .flat_map(|c| &c.segments)
            .all(|s| s.surface != "魔法剣")
    );
}

#[test]
fn the_same_input_and_versions_give_the_same_candidates() {
    let a = index(true);
    assert_eq!(a, index(true));
    let index = Index::open(&a).unwrap();
    let first = convert(&index, "まほうけんをつかう", 16).unwrap();
    for _ in 0..3 {
        assert_eq!(convert(&index, "まほうけんをつかう", 16).unwrap(), first);
    }
}

#[test]
fn unknown_characters_stay_as_typed() {
    let bytes = index(false);
    let out = convert(&Index::open(&bytes).unwrap(), "ぬをつかう", 1).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].text, "ぬを使う");
    assert_eq!(out[0].segments[0].source, None);
}

#[test]
fn crlf_bom_and_tiny_reads_give_the_same_index() {
    struct Tiny(Vec<u8>);
    impl Bytes for Tiny {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError> {
            // 境界をまたぐ読取を試すため、作成側の読取長はそのまま受ける。
            self.0.read(offset, length)
        }
    }
    let crlf = format!("\u{feff}{}", WORDS.replace('\n', "\r\n"));
    let (w, c, p) = (Tiny(v(&crlf)), connection(), v(POS));
    let sources = [
        Source {
            role: Role::Words,
            bytes: &w,
        },
        src(Role::Connection, &c),
        src(Role::PosNames, &p),
    ];
    let a = build_vec(&sources, None).unwrap();
    let out = convert(&Index::open(&a).unwrap(), "まほうけんをつかう", 1).unwrap();
    assert_eq!(out[0].text, "魔法県を使う");
}

#[test]
fn invalid_sources_and_limits_fail_explicitly() {
    let (c, p, w) = (connection(), v(POS), v(WORDS));
    let code =
        |sources: &[Source], model: Option<&str>| build_vec(sources, model).unwrap_err().code;
    let bad_pos = v("あ\t9\t1\t1\t亜\n");
    let short_line = v("あ\t1\t1\t1\n");
    let base = |words: &Vec<u8>| -> Vec<Vec<u8>> { vec![words.clone(), c.clone(), p.clone()] };
    let make = |b: &Vec<Vec<u8>>| -> Vec<(Role, Vec<u8>)> {
        vec![
            (Role::Words, b[0].clone()),
            (Role::Connection, b[1].clone()),
            (Role::PosNames, b[2].clone()),
        ]
    };
    let run = |parts: &[(Role, Vec<u8>)], model: Option<&str>| {
        let sources: Vec<Source> = parts.iter().map(|(r, b)| src(r.clone(), b)).collect();
        code(&sources, model)
    };
    let good = make(&base(&w));
    assert_eq!(run(&good, Some("mozc-connection:00:4")), "lattice-model");
    let sources: Vec<Source> = good.iter().map(|(r, b)| src(r.clone(), b)).collect();
    let model = build(&sources, None, &mut Vec::new()).unwrap();
    assert!(model.starts_with("mozc-connection:") && model.ends_with(":4"));
    assert!(build(&sources, Some(&model), &mut Vec::new()).is_ok());
    assert_eq!(run(&make(&base(&bad_pos)), None), "lattice-model");
    assert_eq!(run(&make(&base(&short_line)), None), "lattice-source");
    assert_eq!(run(&good[..2], None), "lattice-config");
    let mut many = good.clone();
    while many.len() <= MAX_SOURCES {
        many.push((Role::Words, w.clone()));
    }
    assert_eq!(run(&many, None), "lattice-config");
    let mut short = good.clone();
    short[1].1 = v("4\n0\n1\n");
    assert_eq!(run(&short, None), "lattice-source");
    let mut bad_list = good.clone();
    bad_list.push((
        Role::List(ListDecl::default()),
        v("まほうけん\t魔法剣\t0\n"),
    ));
    assert_eq!(run(&bad_list, None), "lattice-source");
    let mut unknown_pos = good.clone();
    unknown_pos.push((
        Role::List(ListDecl {
            pos: "形容詞".into(),
            ..ListDecl::default()
        }),
        v(LIST),
    ));
    assert_eq!(run(&unknown_pos, None), "lattice-config");

    let bytes = index(true);
    let index = Index::open(&bytes).unwrap();
    assert_eq!(convert(&index, "", 16).unwrap_err().code, "lattice-limit");
    assert_eq!(
        convert(&index, &"あ".repeat(65), 16).unwrap_err().code,
        "lattice-limit"
    );
    let cut = bytes[..bytes.len() - 1].to_vec();
    assert!(Index::open(&cut).is_err());
    let mut broken = bytes.clone();
    let at = broken.len() - 80;
    broken[at] = b'X';
    assert_eq!(
        Index::open(&broken).err().unwrap().code,
        "lattice-not-prepared"
    );
}

/// 手元の Mozc OSS 辞書での一致率。DIYIME_MOZC_DIR に辞書のフォルダーを指定する。
#[test]
#[ignore]
fn mozc_evaluation_exact_match() {
    use std::cell::Cell;
    struct Counted<'a>(&'a [u8], &'a Cell<usize>);
    impl Bytes for Counted<'_> {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, CoreError> {
            self.1.set(self.1.get() + 1);
            self.0.read(offset, length)
        }
    }
    let dir = std::path::PathBuf::from(std::env::var("DIYIME_MOZC_DIR").unwrap());
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    let words: Vec<Vec<u8>> = (0..10)
        .map(|i| read(&format!("dictionary{i:02}.txt")))
        .collect();
    let (c, p) = (read("connection_single_column.txt"), read("id.def"));
    let mut sources: Vec<Source> = words.iter().map(|w| src(Role::Words, w)).collect();
    sources.push(src(Role::Connection, &c));
    sources.push(src(Role::PosNames, &p));
    let start = std::time::Instant::now();
    let bytes = build_vec(&sources, None).unwrap();
    eprintln!("build {:?} index {} bytes", start.elapsed(), bytes.len());
    let reads = Cell::new(0);
    let counted = Counted(&bytes, &reads);
    let index = Index::open(&counted).unwrap();
    let eval = String::from_utf8(read("evaluation.tsv")).unwrap();
    let (mut cases, mut exact, mut times, mut most) = (0, 0, Vec::new(), 0);
    for line in eval.lines().skip(1) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 5 || f[0] != "OK:" {
            continue;
        }
        let before = reads.get();
        let t = std::time::Instant::now();
        let out = convert(&index, f[1], 16).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        most = most.max(reads.get() - before);
        cases += 1;
        exact += usize::from(out[0].text == f[2]);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    eprintln!(
        "cases {cases} exact {exact} ms p50 {:.3} p95 {:.3} p99 {:.3} reads/case avg {} max {most}",
        q(0.5),
        q(0.95),
        q(0.99),
        reads.get() / cases
    );
    assert!(exact >= 440, "exact {exact}");

    // 4 KiB 窓：変換ごとに空から（Host は呼出しごとに新しい Store なので通常はこちら）と、
    // 変換をまたいで保持した場合（16 MiB まで、参考）。
    for (label, keep) in [("cold", false), ("warm 16MiB", true)] {
        let mut warm = WindowCache::new(&bytes, 4096, 16 << 20);
        let (mut total, mut most, mut cases) = (0, 0, 0);
        let mut times = Vec::new();
        for line in eval.lines().skip(1) {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 5 || f[0] != "OK:" {
                continue;
            }
            let mut fresh = WindowCache::new(&bytes, 4096, 16 << 20);
            let cache = if keep { &mut warm } else { &mut fresh };
            let before = cache.fetches();
            let t = std::time::Instant::now();
            let index = Index::open(&*cache).unwrap();
            let out = convert(&index, f[1], 16).unwrap();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            assert!(!out.is_empty());
            let n = cache.fetches() - before;
            total += n;
            most = most.max(n);
            cases += 1;
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
        eprintln!(
            "{label}: fetches/case avg {} max {most}; ms p50 {:.3} p99 {:.3}",
            total / cases,
            q(0.5),
            q(0.99)
        );
    }
}

// ---- 探索中の補正（本体 #425） ----

fn texts(out: &[Candidate]) -> Vec<&str> {
    out.iter().map(|c| c.text.as_str()).collect()
}

#[test]
fn an_empty_bias_gives_exactly_the_unbiased_result() {
    let bytes = index(true);
    let index = Index::open(&bytes).unwrap();
    for input in ["まほうけんをつかう", "けん", "ぬをつかう"] {
        assert_eq!(
            convert_with(&index, input, 16, &Bias::default(), BiasScale::default()).unwrap(),
            convert(&index, input, 16).unwrap()
        );
    }
}

#[test]
fn a_learned_or_weighted_word_wins_inside_the_sentence_and_hidden_words_never_appear() {
    let bytes = index(false);
    let index = Index::open(&bytes).unwrap();
    let plain = convert(&index, "まほうけんをつかう", 16).unwrap();
    assert_eq!(plain[0].text, "魔法県を使う");
    // 「剣」(3〜5文字目) を1回確定していれば、文の中で「剣」が選ばれる。
    let mut learned = Bias::default();
    learned.add_count(3, 5, "剣", 1);
    let out = convert_with(
        &index,
        "まほうけんをつかう",
        16,
        &learned,
        BiasScale::default(),
    )
    .unwrap();
    assert_eq!(out[0].text, "魔法剣を使う");
    assert_eq!(out[0].cost, plain[0].cost + 200 - 2000);
    // 手動の重み：正で前へ、負で後ろへ。
    let mut weighted = Bias::default();
    weighted.add_weight(3, 5, "剣", 50);
    let out = convert_with(
        &index,
        "まほうけんをつかう",
        16,
        &weighted,
        BiasScale::default(),
    )
    .unwrap();
    assert_eq!(out[0].text, "魔法剣を使う");
    let mut down = Bias::default();
    down.add_weight(3, 5, "県", -100);
    let out = convert_with(
        &index,
        "まほうけんをつかう",
        16,
        &down,
        BiasScale::default(),
    )
    .unwrap();
    assert_eq!(out[0].text, "魔法剣を使う");
    // 抑制は回数や重みより強く、組み合わせのどこにも出ない。
    let mut hidden = Bias::default();
    hidden.add_suppressed(3, 5, "県");
    hidden.add_count(3, 5, "県", 5);
    let out = convert_with(
        &index,
        "まほうけんをつかう",
        16,
        &hidden,
        BiasScale::default(),
    )
    .unwrap();
    assert!(
        out.iter()
            .all(|c| c.segments.iter().all(|s| s.surface != "県")),
        "{:?}",
        texts(&out)
    );
    // 同じ表記でも区間（読み）が違えば別の語。
    let mut elsewhere = Bias::default();
    elsewhere.add_count(0, 3, "剣", 9);
    let out = convert_with(
        &index,
        "まほうけんをつかう",
        16,
        &elsewhere,
        BiasScale {
            phrases: false,
            ..BiasScale::default()
        },
    )
    .unwrap();
    assert_eq!(out, plain);
}

#[test]
fn a_sentence_committed_before_comes_back_as_one_phrase() {
    let bytes = index(false);
    let index = Index::open(&bytes).unwrap();
    // 辞書にない組み合わせ「魔砲剣」は普通は出ない。
    let plain = convert(&index, "まほうけん", 16).unwrap();
    assert!(!texts(&plain).contains(&"魔砲剣"));
    let mut bias = Bias::default();
    bias.add_count(0, 5, "魔砲剣", 1);
    let out = convert_with(&index, "まほうけん", 16, &bias, BiasScale::default()).unwrap();
    assert_eq!(out[0].text, "魔砲剣", "{:?}", texts(&out));
    assert_eq!(out[0].segments.len(), 1);
    assert_eq!(out[0].segments[0].source, None);
    // 句を足さない設定では出ない。
    let off = BiasScale {
        phrases: false,
        ..BiasScale::default()
    };
    assert_eq!(
        convert_with(&index, "まほうけん", 16, &bias, off).unwrap(),
        plain
    );
    // 既定では、入力の一部だけの句は足さない。足す設定なら、その区間の語として使える。
    assert_eq!(
        convert_with(
            &index,
            "まほうけんをつかう",
            16,
            &bias,
            BiasScale::default()
        )
        .unwrap(),
        convert(&index, "まほうけんをつかう", 16).unwrap()
    );
    let partial = BiasScale {
        partial_phrases: true,
        ..BiasScale::default()
    };
    let out = convert_with(&index, "まほうけんをつかう", 16, &bias, partial).unwrap();
    assert_eq!(out[0].text, "魔砲剣を使う", "{:?}", texts(&out));
    // 抑制した句・入力全体の表記は出ない。
    let mut hidden = bias.clone();
    hidden.add_suppressed(0, 5, "魔砲剣");
    hidden.add_suppressed(0, 5, "魔法県");
    let out = convert_with(&index, "まほうけん", 16, &hidden, BiasScale::default()).unwrap();
    assert!(
        !texts(&out).contains(&"魔砲剣") && !texts(&out).contains(&"魔法県"),
        "{:?}",
        texts(&out)
    );
    // 重みが負・0 の組は句にしない。
    let mut negative = Bias::default();
    negative.add_weight(0, 5, "魔砲剣", -5);
    assert_eq!(
        convert_with(&index, "まほうけん", 16, &negative, BiasScale::default()).unwrap(),
        plain
    );
}

#[test]
fn hiding_every_way_through_a_position_leaves_no_candidate_instead_of_failing() {
    let bytes = index(false);
    let index = Index::open(&bytes).unwrap();
    let mut bias = Bias::default();
    bias.add_suppressed(0, 1, "ぬ");
    assert!(
        convert_with(&index, "ぬ", 16, &bias, BiasScale::default())
            .unwrap()
            .is_empty()
    );
}
