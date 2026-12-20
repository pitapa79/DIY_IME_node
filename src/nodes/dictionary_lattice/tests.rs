use super::*;

const POS: &str = "0 BOS/EOS,*,*,*,*,*,*\n1 名詞,一般,*,*,*,*,*\n2 助詞,格助詞,一般,*,*,*,を\n3 動詞,自立,*,*,五段・ワ行促音便,基本形,使う\n";
const WORDS: &str = "まほう\t1\t1\t3000\t魔法\nけん\t1\t1\t3000\t剣\nけん\t1\t1\t2800\t県\nを\t2\t2\t100\tを\nつかう\t3\t3\t2000\t使う\n";
const LIST: &str = "reading\tsurface\tweight\nまほうけん\t魔法剣\t0\n";

fn connection() -> String {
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
    s
}

fn index(list: bool) -> Vec<u8> {
    let c = connection();
    let mut sources = vec![
        Source {
            role: Role::Words,
            bytes: WORDS.as_bytes(),
        },
        Source {
            role: Role::Connection,
            bytes: c.as_bytes(),
        },
        Source {
            role: Role::PosNames,
            bytes: POS.as_bytes(),
        },
    ];
    if list {
        sources.push(Source {
            role: Role::List(ListDecl::default()),
            bytes: LIST.as_bytes(),
        });
    }
    build(&sources, None).unwrap()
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
        &sha256::digest(LIST.as_bytes())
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
    let b = index(true);
    assert_eq!(a, b);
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
fn invalid_sources_and_limits_fail_explicitly() {
    let c = connection();
    let code = |sources: &[Source], model: Option<&str>| build(sources, model).unwrap_err().code;
    let base = |words: &'static str| {
        vec![
            Source {
                role: Role::Words,
                bytes: words.as_bytes(),
            },
            Source {
                role: Role::Connection,
                bytes: c.as_bytes(),
            },
            Source {
                role: Role::PosNames,
                bytes: POS.as_bytes(),
            },
        ]
    };
    assert_eq!(
        code(&base(WORDS), Some("mozc-connection:00:4")),
        "lattice-model"
    );
    let model = model_id(c.as_bytes()).unwrap();
    assert!(build(&base(WORDS), Some(&model)).is_ok());
    assert_eq!(code(&base("あ\t9\t1\t1\t亜\n"), None), "lattice-model");
    assert_eq!(code(&base("あ\t1\t1\t1\n"), None), "lattice-source");
    assert_eq!(code(&base(WORDS)[..2], None), "lattice-config");
    let mut many = base(WORDS);
    while many.len() <= MAX_SOURCES {
        many.push(Source {
            role: Role::Words,
            bytes: WORDS.as_bytes(),
        });
    }
    assert_eq!(code(&many, None), "lattice-config");
    let short = "4\n0\n1\n";
    assert_eq!(
        code(
            &[
                base(WORDS).remove(0),
                Source {
                    role: Role::Connection,
                    bytes: short.as_bytes()
                },
                Source {
                    role: Role::PosNames,
                    bytes: POS.as_bytes()
                }
            ],
            None
        ),
        "lattice-source"
    );
    let mut bad_list = base(WORDS);
    bad_list.push(Source {
        role: Role::List(ListDecl::default()),
        bytes: "まほうけん\t魔法剣\t0\n".as_bytes(),
    });
    assert_eq!(code(&bad_list, None), "lattice-source");
    let mut unknown_pos = base(WORDS);
    unknown_pos.push(Source {
        role: Role::List(ListDecl {
            pos: "形容詞".into(),
            ..ListDecl::default()
        }),
        bytes: LIST.as_bytes(),
    });
    assert_eq!(code(&unknown_pos, None), "lattice-config");

    let bytes = index(true);
    let index = Index::open(&bytes).unwrap();
    assert_eq!(convert(&index, "", 16).unwrap_err().code, "lattice-limit");
    assert_eq!(
        convert(&index, &"あ".repeat(65), 16).unwrap_err().code,
        "lattice-limit"
    );
    assert_eq!(
        Index::open(&bytes[..bytes.len() - 1]).err().unwrap().code,
        "lattice-not-prepared"
    );
    let mut broken = bytes.clone();
    broken[0] = b'X';
    assert!(Index::open(&broken).is_err());
}

/// 手元の Mozc OSS 辞書での一致率。DIYIME_MOZC_DIR に辞書のフォルダーを指定する。
#[test]
#[ignore]
fn mozc_evaluation_exact_match() {
    let dir = std::path::PathBuf::from(std::env::var("DIYIME_MOZC_DIR").unwrap());
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    let words: Vec<Vec<u8>> = (0..10)
        .map(|i| read(&format!("dictionary{i:02}.txt")))
        .collect();
    let (c, p) = (read("connection_single_column.txt"), read("id.def"));
    let mut sources: Vec<Source> = words
        .iter()
        .map(|w| Source {
            role: Role::Words,
            bytes: w,
        })
        .collect();
    sources.push(Source {
        role: Role::Connection,
        bytes: &c,
    });
    sources.push(Source {
        role: Role::PosNames,
        bytes: &p,
    });
    let start = std::time::Instant::now();
    let bytes = build(&sources, None).unwrap();
    eprintln!("build {:?} index {} bytes", start.elapsed(), bytes.len());
    let index = Index::open(&bytes).unwrap();
    let eval = String::from_utf8(read("evaluation.tsv")).unwrap();
    let (mut cases, mut exact, mut times) = (0, 0, Vec::new());
    for line in eval.lines().skip(1) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 5 || f[0] != "OK:" {
            continue;
        }
        let t = std::time::Instant::now();
        let out = convert(&index, f[1], 16).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        cases += 1;
        exact += usize::from(out[0].text == f[2]);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    eprintln!(
        "cases {cases} exact {exact} ms p50 {:.3} p95 {:.3} p99 {:.3}",
        q(0.5),
        q(0.95),
        q(0.99)
    );
    assert!(exact >= 440, "exact {exact}");
}
