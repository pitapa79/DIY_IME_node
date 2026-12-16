# experimental.dictionary-exact-merge v1

[本体 #385](https://github.com/pitapa79/DIY_IME/issues/385) で作成した独立ゲスト。[Node #149](https://github.com/pitapa79/DIY_IME_node/issues/149) で個別配布の台帳に追加。標準同梱と導入時の検査は[本体 #408](https://github.com/pitapa79/DIY_IME/issues/408)で扱う。辞書やパスを受け取らず、既存の完全一致検索が返す Choice だけを扱う。

```text
              ┌→ text.dictionary-exact (G) → a ┐
同じ読み Text ┤                                  ├→ experimental.dictionary-exact-merge → out
              └→ text.dictionary-exact (S) → b ┘
```

設定は `{"count":2}` が既定。1〜4 の整数を指定し、a, b, c, d の先頭からその数だけ接続する。入力はすべて同じ読みの text.dictionary-exact@1 の結果に限る。個々の検索の許可、版、取得、失効は本体の責務。ゲスト単体では入力の由来を証明できない。

- ポート順、次いで辞書の行順に採用。同一表記は先着のスコアを保持。異なる辞書の点数を比較しない。重複除去後の先頭64候補までを返し、その後の入力も検査する。
- スコアなしの単独候補は不一致。全辞書が不一致のときだけ共通の原文を一つ返す。スコア付きの原文と空入力を区別する。
- 全入力が NoOutput なら NoOutput。一部だけの NoOutput、欠落、個数違い、不一致原文の食い違い、不正な候補はエラー。一般の Choice 結合や文節の混合探索には使わない。

リポジトリのルートで検査する。依存バージョンはルートの Cargo.lock に固定する。公式のパッケージは scripts/build-node-releases.mjs で生成し、他の種類を拒否すること、定義の一致、要求権限が空であることを検査する。

```sh
cargo fmt --all -- --check
cargo test --locked -p dictionary-exact-merge
cargo clippy --locked -p dictionary-exact-merge --all-targets -- -D warnings
cargo build --locked --release -p dictionary-exact-merge --target wasm32-unknown-unknown
node wasm/dictionary-exact-merge/check.mjs target/wasm32-unknown-unknown/release/dictionary_exact_merge.wasm
```
