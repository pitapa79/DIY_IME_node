# experimental.learning-rerank v1

[本体 #416](https://github.com/pitapa79/DIY_IME/issues/416)（辞書学習の並べ替え）の独立ゲスト。処理は `src/nodes/learning_rerank`（`src/lib.rs` で `learning_rerank` として読み込む）（[説明](../../examples/nodes/learning_rerank/README.md)）と同じで、このクレートはそれを ServiceNode として包むだけ。2026-12-18 にメンテナーが標準同梱を承認した。0.2.1 で手動の調整（`weights`・`suppressed`、本体 #419）の入力を足した。権限・資源は使わない。

既定の種類別ビルドや他のサービスノードの Wasm を変えないよう、ノードのコードは専用の機能 `learning-rerank`（と開発用の `opt-in-nodes`）でだけ作る。

```sh
cargo test --locked -p learning-rerank
cargo build --locked --release -p learning-rerank --target wasm32-unknown-unknown
node wasm/learning-rerank/check.mjs target/wasm32-unknown-unknown/release/learning_rerank.wasm
```
