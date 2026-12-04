# 承認済みノードの任意配布用パッケージ

[メンテナー承認](https://github.com/pitapa79/DIY_IME_node/issues/129#issuecomment-7398475724)と [Node #130](https://github.com/pitapa79/DIY_IME_node/issues/130) に基づく。公式採用済みの次の8件を個別に導入できるパッケージとして生成する。kind、版、入出力、設定、権限要求は従来の契約に従う。

| kind | 版 |
| --- | ---: |
| `experimental.flow-branch` | 1 |
| `experimental.flow-input-select` | 1 |
| `experimental.text-compare` | 1 |
| `experimental.text-kana-width` | 1 |
| `experimental.text-mapping` | 1 |
| `experimental.text-regex-replace` | 1 |
| `experimental.text-regex-search` | 1 |
| `experimental.text-unicode-normalize` | 1 |

`adopted-optional` は標準48件に承認済み8件を加えた別Wasmを作る。製品用の任意配布パッケージは8件だけを選ぶ。従来の開発用 `opt-in-nodes` は39件を引き続き利用できる。任意配布用Wasmは未採用31件を `unknown-kind` で拒否する。

## 生成と検査

Windows、PowerShell 7、Rust 1.90.0 GNU、その自己完結リンカーと `wasm32-unknown-unknown` を使う。比較元には、変更前の [`0f3d6fd9c4afa4876f7c2b3e1afd4ea64b820059`](https://github.com/pitapa79/DIY_IME_node/commit/0f3d6fd9c4afa4876f7c2b3e1afd4ea64b820059) をクリーンな別ディレクトリにチェックアウトする。生成元も、成果物の出自として記録するコミットのクリーンなチェックアウトを使う。そのルートで CI と同じ検査を実行する。

```powershell
./scripts/build-optional-packages.ps1 -SourceCommit (git rev-parse HEAD) -BaselineRoot ../node-baseline -Output target/optional-nodes -Isolated
```

検査は変更前と現在の既定Wasmおよび [大規模辞書 v2 の producer / consumer](ranked-dictionary-probe.md) を同じツールチェーンとパス付け替えで生成し、各 SHA-256 の一致を確認する。承認8件と通常48件の実Wasm定義、対象外の拒否、[候補の境界条件](adoption-candidates.md#実wasmでの境界確認)、DIY2NODEフレーム、チェックサム、権限要求が空であること、既存出力の上書き拒否も検査する。既定48件のパッケージ生成と辞書 v1 companion の broker 回帰は同じ [Windows CI](../.github/workflows/node-contracts.yml) の独立工程で行う。

## 成果物と本体への引継ぎ

CI の `optional-nodes-<full SHA>` には以下をまとめる。

- 既存形式の `.diynode` 8件。識別子は `official.<kind>`。各ファイルに同じ任意配布用Wasmを内包する。
- `optional.wasm` と `optional-index.json`。索引にソース、Wasm、パッケージごとの SHA-256、サイズ、kind、版、分類、採用状態を記録する。
- `build-receipt.json` と `adoption-candidates-report.json`。生成元の完全SHA、ツールチェーン、機能、成果物ハッシュ、既定Wasmと大規模辞書の比較元と結果、境界検査の結果を照合できる。
- `notices/`。Wasm の固定依存から許諾文と著作権表示を取得し、クレートの版・許諾・ファイルハッシュを `provenance.json` に記録する。

本体は [DIY_IME #281](https://github.com/pitapa79/DIY_IME/issues/281) で、引き渡したコミットと成果物のハッシュを固定する。既定の公式索引と同梱物は従来の pin を使い続ける。任意配布の実行には既存の承認手順を使用する。任意配布Wasmを更新すると配布対象8件の実行 identity が変わり得るため、更新時は個別に承認を確認する。本体の Editor と実IME経路での確認は #281 の範囲。
