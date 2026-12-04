# 公式採用の条件付き候補24件の確認（#129）

- 状態: 技術確認と採用判断の記録。
- メンテナー判断（2026-12-03 JST、#129）:
  - 公式採用は4件とする（`text.romaji-to-hiragana`、`text.dictionary-exact`、`text.select-candidates`、`text.stringify`）。
  - 標準同梱は現行48件のまま。
  - 条件付き候補24件は、AIが確認してから改めて提示する。
- 再現: `./scripts/check-wasm-runtime.ps1 -Isolated`（Windows 自動試験の「Real Wasm in AppContainer and Job」工程）。候補だけを確かめるときは `scripts/check-adoption-candidates.ps1`。

## 採用状態（2026-12-03 JST、メンテナー判断、#129）

| 対象 | 採用状態 | 配布 |
| --- | --- | --- |
| `text.romaji-to-hiragana`、`text.dictionary-exact`、`text.select-candidates`、`text.stringify` | 公式採用 | 標準同梱（現行どおり） |
| 基本操作16件（上の表） | 公式採用 | 標準同梱（現行どおり）。kind・版・設定・実行バイトは変えない |
| opt-in 8件（上の表） | 公式採用 | 任意配布。#130 の配布経路ができてから配る。標準同梱はしない |
| そのほかの同梱済み・opt-in のノード | 実験・互換・保留のまま | 現行どおり |

採用状態は、配布索引の `status` 欄（`experimental` など）とは別の軸である。`status` 欄は配布索引にだけあり、パッケージのマニフェストと実行バイトには入っていない。表示を合わせる場合は、本体の配布索引の更新として別に行う。kind 名の `experimental.` 前置は、保存済みグラフとの互換のため変えない。

## 対象

| 区分 | kind（`experimental.` を省略） |
| --- | --- |
| 同梱済みの基本操作 16件 | text-replace, text-split, text-concat, text-trim, text-prefix, text-suffix, text-extract, text-case, hiragana-katakana, katakana-hiragana, whitespace-collapse, choice-sort, choice-deduplicate, choice-top-n, choice-merge, choice-threshold |
| opt-in 8件 | text-unicode-normalize, text-kana-width, text-mapping, text-compare, text-regex-search, text-regex-replace, flow-branch, flow-input-select |

#129 の分類案は基本操作16件を列挙していなかったため、上の16件は Claude が選んだ。選んだのは、同梱済みの実験35件のうち、文字列と候補の汎用操作で、日本語入力のグラフでよく使う見込みのものである。スコア・Packet・Sequence 系と記号・改行系は「実験のまま」とした。

## 実Wasmでの境界確認

opt-in 機能を有効にした実Wasm（`--features opt-in-nodes`）で、各 kind について次の8件を実行する。自動試験では、AppContainer と Job の中で実行する。

| 件 | 内容 | 合格条件 |
| --- | --- | --- |
| validate-default | 既定設定の検査 | 有効 |
| validate-unknown-field | 既定設定に未知の項目を追加 | 拒否 |
| execute-empty | 空文字列、空の Choice や Sequence | 宣言した出力形で結果を返すか、構造化された拒否 |
| execute-unicode | 濁点の合成文字・絵文字・ZWJ・半角カナ・全角空白・CRLF | 結果を返す |
| execute-large | 4,096文字、または256件 | 宣言した出力形で結果を返すか、構造化された拒否 |
| execute-no-output | すべての入力が NoOutput | 同上 |
| execute-wrong-root | 宣言と違う形の Packet | 同上 |
| execute-invalid-config | 未知の項目を含む設定で実行 | 拒否 |

いずれの件でも、トラップ・燃料切れ・構造化されていない失敗が起きたら、その時点で検査全体が失敗する。正規表現の2件は、パターン長の上限（1,024バイト）の内側にある、コンパイル後の大きさが上限を超える式を、設定の段階で拒否することも確かめる。

### 結果（ローカル、Windows 11、Wasmtime 50.0.1、release Wasm）

- 24件すべて、192件の境界確認に合格した。
- 全件の共通の結果は次のとおり。
  - 未知の設定項目は `invalid-config` で拒否した。
  - 宣言と違う形の入力は `invalid-root` で拒否した。
  - 空・Unicode・最大長・NoOutput の入力で、宣言どおりの出力を返した。
- 例外は `flow-input-select` だけで、宣言と違う形の入力も受け付けた（任意の Packet を選ぶノードなので、仕様どおり）。
- `flow-branch` の `selector` は分岐先（`a`/`b`）を表す制御入力なので、境界確認では `a` を与えた。不正な値の拒否は `check-opt-in-nodes.ps1` で確認済み。
- 1 kind あたり8件の一括実行で、プロセス起動を含めて約0.23〜0.26秒だった。

自動試験の AppContainer 内での結果は、PR の CI で確認する。

## 依存ライセンス

opt-in 機能を有効にしたときに Wasm に入る外部依存は、いずれも利用制限の少ない許諾である。

| crate | 版 | 許諾 | 使うノード |
| --- | --- | --- | --- |
| regex / regex-automata / regex-syntax | 1.13.2 / 0.4.19 / 0.8.12 | MIT OR Apache-2.0 | text-regex-search, text-regex-replace |
| aho-corasick / memchr | 1.1.5 / 2.8.3 | Unlicense OR MIT | 同上（regex 経由） |
| unicode-normalization / tinyvec | 0.1.26 / 1.13.3 | (MIT OR Apache-2.0) AND Unicode-3.0 / Zlib OR Apache-2.0 OR MIT | text-unicode-normalize |
| unicode-segmentation | 1.13.3 | MIT OR Apache-2.0 | text-length（候補外） |

配布するときは、本体の `distribution/official/notices/` と同じ方式で、許諾文と著作権表示を同梱する。Unicode-3.0 は Unicode データの著作権表示が必要である。基本操作16件は、既存の同梱依存（serde、serde_json など）だけを使う。

## 同梱か任意配布か（判断の材料）

- 既定の共通Wasm は 1,025,704 バイト、opt-in を全部含めると 2,921,814 バイトになる。
- 本体の配布物（`distribution/official/`）は、共通Wasm `official.wasm` を1つと、48件のマニフェストを持つ。各パッケージは読み込むときに組み立てる。
  - 配布索引の `bytes`（1件あたり約1MB、合計約49MB）は、組み立て後の大きさである。ディスク上の大きさではない。
  - opt-in を共通Wasm に入れても、配布物の増加は共通Wasm の差（約1.9MB）だけである。
  - 訂正: 2026-12-03 の #129 の記録では「約49MB→最大約140MB」と書いたが、これは誤りだった。
- 共通Wasm に入れた場合の実際の影響は2つある。
  - 48件すべての実行バイトが変わり、保存済みの実行許可の出し直しが要る。
  - IME の起動時にコンパイルする共通Wasm が約2.8倍になり、起動準備の時間が延びるおそれがある。
- 基本操作16件は、すでに同梱済みである。採用しても実行バイトは変わらない。
- 任意配布（#130）は、取り込んだ利用者にだけ影響する。共通Wasm と48件には影響しない。

## 重複・役割の整理

| 似ているもの | 違い |
| --- | --- |
| text-replace / text-regex-replace / text-mapping | 固定文字列1組の置換、正規表現の置換、複数組の最長一致の対応表 |
| hiragana-katakana・katakana-hiragana / text-kana-width | ひらがなとカタカナの変換、全角と半角のカナ幅の変換 |
| text-compare / flow-branch / flow-input-select | 2つの文字列の比較で振り分ける、制御入力で振り分ける、先に届いた入力を選ぶ |

役割が重なっているものは見つからなかった。

## 未確認の範囲

- 実際の文書・TSF 上での動作。
- 長時間の連続実行。
- 本体の通常 Host と Editor を通した操作（本体側の検査で扱う）。
- 各ノードの仕様の妥当性（名前・設定項目の決め方）。仕様はメンテナーの判断であり、この確認は既存の仕様どおりに安全に動くかだけを見ている。
