# ノード `text.zenzai-convert`（任意配布）

Node Issue [#140](https://github.com/pitapa79/DIY_IME_node/issues/140)。本体 [#311](https://github.com/pitapa79/DIY_IME/issues/311)（親 #309）。独立したクレートの Wasm ノード。メンテナーは2026-12-12に、Editorから導入できる任意配布にすることを承認した（既定同梱ではない）。標準ノードの登録とほかの kind のリリースは変わらない。

## 役割

Zenzai 型のかな漢字変換。辞書などが作った下書きを、本体のローカル推論（[本体 docs/security/local-inference.md](https://github.com/pitapa79/DIY_IME/blob/main/docs/security/local-inference.md)）で zenz モデルに検証させ、食い違った所からだけモデルに続きを生成させる。推論は本体の隔離されたWorkerで動き、このノードは要求を組み立てて応答を読むだけ。文章はPCの外へ送らない。

| ポート | 向き | 型 | 内容 |
| --- | --- | --- | --- |
| `reading` | 入力・必須 | Text | 読み（ひらがな・カタカナ）。カタカナにしてプロンプトにする |
| `draft` | 入力・任意 | Text | 辞書などの下書き |
| `context` | 入力・任意 | Text | 左文脈（末尾40文字を使う） |
| `out` | 出力 | Text | 変換結果 |
| `candidates` | 出力 | Choice | 変換結果と、異なる場合は元の下書き |

設定は `maxTokens`（1〜256、既定64）だけ。

## 処理

1. 下書きがあれば `verify`。すべてのトークンが一致すれば下書きを採用する（推論1回）。
2. 食い違いがあれば、一致した部分＋モデルの修正を接頭にして `generate`（推論2回）。
3. 下書きがなければ `generate`（推論1回）。
4. 推論の応答がエラーなら、下書き（なければ読み）をそのまま出す。推論そのものの失敗・期限切れは本体がエラーとして扱う。

プロンプトは zenz v3 形式：`[U+EE02 左文脈] U+EE00 カタカナの読み U+EE01`。読みの空白は全角空白、改行は除く。

## パッケージ

[ノードの独立リリース](independent-node-releases.md)の台帳に `text.zenzai-convert` として載り、CI が `official.text.zenzai-convert` の DIY2NODE パッケージを作る。マニフェストは `{"id":"inference.use","binding":"zenz"}` だけを宣言する。本体のホストに同名の推論の束縛（登録済みモデルのSHA-256）が設定され、利用者が「推論の利用」に同意したときだけ使える。

このノードはディスパッチ表（`registry.rs`）を使わず、自分のクレートを kind の選択なしでビルドする（`scripts/build-node-releases.mjs` の `SERVICE_CRATES`）。パッケージの `node` には [`wasm/zenzai-convert/definition.json`](../wasm/zenzai-convert/definition.json) を入れる。この内容がクレートの定義と同じことは単体テストで、実際の Wasm が同じ定義を答えることはリリースのビルドで確かめる。

## 検査

- ネイティブ：`cargo test -p diyime2-zenzai-convert-guest`（プロンプト、下書き一致・修正・生成、エラー時の代替、設定の検査）。
- 本体との組み合わせ（任意・手元）：`scripts/check-zenzai-host.mjs`。本体のホスト・推論Worker・固定の llama.cpp と、利用者の zenz モデル（`DIY_IME_ZENZ_MODEL`）が必要なので CI では実行しない。開発PC（Ryzen 7 7800X3D）で、下書きなしの生成・誤った下書き「京葉いい天気ですね」の修正・正しい下書きの採用がすべて「今日はいい天気ですね」になり、起動済みの状態で下書きの検証を含む変換が約0.17秒。

## 未対応

- 文節ごとの候補とスコア（本体 #307 の文節ツリー表示用の `segments`）。
- 下書きを複数（Choice）受け取って検証する方式と、Zenzai本来の「辞書を制約付きで引き直す」反復。
- 既定同梱（メンテナーの判断事項）。
