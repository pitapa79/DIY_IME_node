# text.dictionary-lattice v1

複数の辞書を合わせて、読みの一文をまとめて変換する（[本体 #424](https://github.com/pitapa79/DIY_IME/issues/424)、[Node #179](https://github.com/pitapa79/DIY_IME_node/issues/179)）。2026-12-21 にメンテナーが配布と標準同梱を承認した。処理は `src/nodes/dictionary_lattice`、Host との受け渡しは `src/dictionary_lattice_guest.rs` にある。

- 要求する能力は `dictionary.read`（束縛名 `lattice`）だけ。読取の同意はファイルごとに Host が求める。
- 設定 `sources` は、本体が役割つきの辞書集合から導出する。既定値の空の `sources` は未配線の状態で、準備と実行は拒否する。
- 辞書は含まない。語彙・接続表・品詞名（id.def）を利用者が用意する。
- Wasm は3つある。パッケージに入るのは、自己紹介と設定の検査に答えるもの。Host に何も要求しないので、読取の許可がない導入時の検査でも動く。
- 索引を作る `lattice-dictionary-producer.wasm`（`producer` feature）と、索引を引く `lattice-dictionary-consumer.wasm`（`consumer` feature）は別に作り、`releases/companions.json` にハッシュを記録する。本体は両方を固定したハッシュで照合して使う。
