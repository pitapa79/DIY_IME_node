# 全件辞書索引の Wasm 試作

[Node #127](https://github.com/pitapa79/DIY_IME_node/issues/127) の実験用。
親課題は [DIY_IME #257](https://github.com/pitapa79/DIY_IME/issues/257)。
登録済みパッケージと既定の辞書 companion は従来のビルドを使用する。

## ビルド

```powershell
cargo build --locked --release --target wasm32-unknown-unknown -p diyime2-dictionary-artifact-guest --target-dir target/large-producer --features large-dictionary-probe,producer
cargo build --locked --release --target wasm32-unknown-unknown -p diyime2-dictionary-artifact-guest --target-dir target/large-consumer --features large-dictionary-probe
cargo test --locked --lib --features large-dictionary-probe,dictionary-artifact-producer dictionary
```

各 target 内の `wasm32-unknown-unknown/release/diyime2_dictionary_artifact_guest.wasm`
を、本体の試験用 Host または資源範囲読取 probe に指定する。

## 形式

`dictionary-ranked-index@2` は、8 バイトの magic `DIYSORT2`、見出し数、
見出し数 + 1 個の相対オフセット表、UTF-16LE レコードからなる。見出し数と
オフセットは little-endian u32。レコードの先頭フィールドは見出し、残りは
候補で、各フィールドを UTF-16 の NUL コードユニットで区切る。見出しは
UTF-16LE のバイト順で一意。
候補の順序が順位となり、グラフには順位に対応する降順のスコアを返す。

producer は 5 MiB 以下の原本を取得し、オフセット、見出し順、UTF-16、件数と
文字数を全件検査した後、Host に不透明な索引を返す。consumer はヘッダー、
隣接するオフセット、該当レコードを範囲読取で確認しながら二分探索する。
検索に成功した読みは全候補を検証して返す。無効な範囲と配送失敗はエラー。
未知語、空入力と NoOutput は現行の辞書ノードと同じ出力を使う。
