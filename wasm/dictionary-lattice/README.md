# text.dictionary-lattice v1

複数の辞書を合わせて、読みの一文をまとめて変換する（[本体 #424](https://github.com/pitapa79/DIY_IME/issues/424)、[Node #179](https://github.com/pitapa79/DIY_IME_node/issues/179)）。2026-12-21 にメンテナーが配布と標準同梱を承認した。処理は `src/nodes/dictionary_lattice`、Host との受け渡しは `src/dictionary_lattice_guest.rs` にある。

- **探索中の補正（本体 #425、Node #182）**：任意の入力 `learned`（確定回数）・`weights`（手動の重み）・`suppressed`（出さない表記）。本体の「探索用の補正」（`search.bias@1`）とつなぐ。各選択肢は Text で、`meta.sourceSpan`（入力の中の区間）と `meta.reading`（その区間の読み）が入力と合うものだけを使う。
  - 抑制した語は格子に入れない。入力全体を抑制した表記は、語の組み合わせでできても出さない。抑制は回数・重みより強い。
  - 回数・重みのある語は費用を変える：回数1回あたり `countBonus`（既定 2000、上限 `maxCountBonus` 既定 20000）下げ、重み1あたり `weightBonus`（既定 30。重みは学習より強い）下げる（負の重みは上げる）。
  - 辞書の1語ではない組（前に確定した文など）は、区間をまたぐ1語（品詞は「名詞,一般」）として足す。費用は、その区間の前向きの最良費用の差から補正を引いた値。既定では入力全体と同じ区間の句だけを足す（`partialPhrases: true` で入力の一部にも足す。評価用の文では、短い読みの学習がほかの文に効いて思わぬ候補が上に来た）。`phrases: false` で足さない。
  - つないでいない・空のときは、補正なしと同じ結果になる。
- 要求する能力は `dictionary.read`（束縛名 `lattice`）だけ。読取の同意はファイルごとに Host が求める。
- 設定 `sources` は、本体が役割つきの辞書集合から導出する。既定値の空の `sources` は未配線の状態で、準備と実行は拒否する。
- 辞書は含まない。語彙・接続表・品詞名（id.def）を利用者が用意する。
- Wasm は3つある。パッケージに入るのは、自己紹介と設定の検査に答えるもの。Host に何も要求しないので、読取の許可がない導入時の検査でも動く。
- 索引を作る `lattice-dictionary-producer.wasm`（`producer` feature）と、索引を引く `lattice-dictionary-consumer.wasm`（`consumer` feature）は別に作り、`releases/companions.json` にハッシュを記録する。本体は両方を固定したハッシュで照合して使う。
