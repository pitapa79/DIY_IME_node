# キーボード配列を考慮した誤入力候補（実験）

`experimental.text-typo-candidates@1` / `TextTypoCandidates`。提案Issue #143 の段階2（作業Issue #144）としての実験実装。opt-in（`opt-in-nodes` 機能）でのみ登録し、正式採用・標準同梱・ノード別配布台帳（`releases/node-releases.json`）への追加は未決定で、この実装をもって昇格しない。

## 契約

- 入力 `in`: ja-Latn / Text（必須）。
- 出力 `out`: ja-Latn / Choice。先頭は常に原文（score 0）、続いて訂正候補（score = −コスト、大きいほど良い）。
- 出力 `r0`〜`r3`: ja-Latn / Text。`r0` は原文、`r1`〜`r3` はコストの小さい順の訂正候補。候補がなければ NoOutput。
  後段の既存ノード（ローマ字→かな、辞書など）は Text しか受け取れないため、順位ごとに分岐して使う（下の例のグラフ）。
- NoOutput の入力にはすべての出力が NoOutput。入力欠落は missing-input、Packet不正は invalid-packet、Text以外は invalid-root、設定不正は invalid-config。入力を変更しない。
- prepare で設定から誤入力モデルを1回だけ作る。未prepareの直接実行は呼び出しごとにモデルを作る（結果は同じ）。

## 設定（完全設定のみ。未知キー・不足キーは invalid-config）

既定値:

```json
{"layout":"qwerty","keys":{},"pairs":[],"neighborDistance":1.5,
 "costs":{"substitution":1.0,"transposition":0.8,"omission":1.5,"doubled":0.5,"intrusion":0.8},
 "units":"romaji","maxEdits":1,"maxCost":2.0,"limit":16,"maxLength":64,"protectTail":0}
```

| キー | 意味 |
| --- | --- |
| `layout` | `qwerty` / `dvorak` / `onishi`（大西配列）/ `custom`（`keys` で座標を指定）/ `none`（距離を使わず `pairs` のみ） |
| `keys` | `custom` のときだけ使う `{"文字":[x,y]}`。1文字ずつ、座標は ±1000 以内 |
| `pairs` | `{"intended","typed","cost"}` の配列。意図した文字→実際に打った文字の個別コスト（方向あり、距離より優先） |
| `neighborDistance` | この距離以内のキー同士を「隣」とみなす |
| `costs` | 置換・隣接入れ替え・打ち漏れ・同じキーの重複・隣のキーの混入の基本コスト。置換と混入はキー距離を掛ける |
| `units` | `romaji`（既定のローマ字表＋ん）/ `none` / 文字列の配列。訂正後の文字列がこの単位に分解できるものだけを候補にする。末尾の打ちかけは有効 |
| `maxEdits` | 訂正の回数（0〜2）。0 で訂正なし |
| `maxCost` | これを超えるコストの候補を出さない |
| `limit` | 訂正候補の最大数（1〜64） |
| `maxLength` | これより長い入力は訂正しない（原文だけを返す） |
| `protectTail` | 末尾の何文字を訂正しないか（打ちかけの保護、0〜16） |

訂正は単位の外の文字（記号・かななど）を新たに増やさない。大文字・配列にない文字は「登録外のキー」として扱い、置換の対象にしない。

## 例のグラフ

`typo-graph.json`: 入力 → 本ノード → `r0`〜`r3` をそれぞれ ローマ字→かな → 辞書（`dictionary.tsv`）→ 順位 k に −k の減点 → `choice-merge` で1つの Choice にまとめ → `select-candidates` で選ぶ → 文字列化。

| 入力 | 結果 |
| --- | --- |
| `nihno` | 日本 |
| `konnnichiha` | 今日は |
| `konnichjiha` | 今日は |
| `nihon`・`konnichiha`（正しい入力） | 日本・今日は（原文が優先） |
| `komichi`（原文が辞書にある） | 小道（訂正候補より原文が優先） |

## 結果と限界

Issue の5例で、目的の文字列が既定設定の訂正候補の何位に入るか（辞書を使わない順位、0始まり）:

| 入力 → 目的 | 順位 |
| --- | --- |
| nihno → nihon | 1 |
| konnnichiha → konnichiha | 0 |
| konnichjiha → konnichiha | 0 |
| konmichiha → konnichiha | 12（上位3件に入らないので例のグラフでは届かない） |
| konnchiha → konnichiha | 既定では候補外（打ち漏れのコストを 0.7 にすると入る） |

- 辞書を見ずにキー配置だけで並べるため、上位数件に正解が入らない場合がある。改善には、Choice の全候補を後段へ流す仕組み（Core の for-each 相当、Level 3 判断）か、辞書で絞り込む探索が必要。
- 順位ごとの減点は例のグラフで固定（0, −1, −2, −3）。コストと辞書の重みを合わせた評価はしていない。
- 物理キー・修飾キー・同時押し・かな入力・大文字の訂正は対象外。

## 速度（参考）

1文字ずつ打つ逐次入力（57文字の文を5回、計285回）での、例のグラフ1回分の時間。**デバッグビルド**、Windows 11、ベースコミット 4552e04。リリースビルドと実Wasmは未計測。

| 設定 | P50 | P95 | P99 | 最大 |
| --- | --- | --- | --- | --- |
| maxEdits=0（訂正なし） | 0.12 ms | 0.16 ms | 0.22 ms | 0.59 ms |
| 既定（maxEdits=1） | 37 ms | 126 ms | 136 ms | 137 ms |
| maxEdits=2 | 636 ms | 1603 ms | 1780 ms | 3163 ms |

入力が長いほど遅くなる（候補ごとに単位分解をやり直すため）。`maxLength` で長い入力の訂正を止められる。maxEdits=2 は対話入力には遅い。

計測: `cargo test --release --all-features --test nodes_text_typo_candidates -- --ignored --nocapture`

## 検査と戻し方

検査: `cargo test --locked --all-features --test nodes_text_typo_candidates`（15件、うち速度計測1件は手動実行）。

戻し方: 対象PRをrevertする。実験kindを使ったグラフは、先に本ノードを外して `input.text` を後段へ直接つなぐ。

対象Issue: #144（提案Issue: #143）
