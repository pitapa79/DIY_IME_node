# ノードの独立リリース

[Node #136](https://github.com/pitapa79/DIY_IME_node/issues/136) の製品用生成。本体の比較（[本体 #290](https://github.com/pitapa79/DIY_IME/issues/290)、PR #296）で、メンテナーは2026-12-10に**ノード別Wasm**を製品生成の基本方式に決めた。ここでは1 kind ごとに1つの Wasm と1つの DIY2NODE パッケージを作る。本体への取込み・同梱リスト・利用者の同意の移行は [本体 #291](https://github.com/pitapa79/DIY_IME/issues/291) の範囲で、この文書では扱わない。

## 仕組み

- **kind の選択**: `cargo rustc --release --lib --target wasm32-unknown-unknown -- --cfg diyime_select --cfg 'diyime_kind="<kind>"'` でビルドすると、[ディスパッチ表](../src/guest/registry.rs) の各行が `#[cfg(any(not(diyime_select), diyime_kind = "<kind>"))]` で囲まれているため、その kind の行だけがコンパイルされ、LTO で他のノードのコードは残らない。`cargo rustc` はこのクレートにだけ cfg を渡すので、依存クレートは kind ごとのビルドで共有される。
- **旧共通版を1バイトも変えない**: `src/guest.rs` の元のディスパッチ表は `#[cfg(not(diyime_select))]` で残し、属性は直前の空行の位置に置いた。新しい表は `guest.rs` の末尾で `mod registry` として読み込む。パニック位置などのソース位置は Wasm に入るため、これで cfg なしの通常ビルド（既定同梱48件・任意8件・辞書コンパニオン）は変更前と同じバイト列になる。`#[rustfmt::skip]` を付けるだけでもバイト列が変わることを確かめたので、使っていない。
- **新しいノードは `registry.rs` だけに足す**: `guest.rs` の元の表は旧共通版とともに凍結されている（任意配布の生成が、既定同梱の Wasm が固定基準と同じバイト列であることを検査している）。`guest.rs` に行を足すと、その後ろのソース位置がずれて全 kind の Wasm が変わる。`registry.rs` は独立したファイルで、パニックする処理を置かないため、行を足してもほかの kind は変わらない。両方の表が同じノードを作ることは単体テストで確かめる。
- **feature**: 既定同梱だった48件は feature なし、承認済み任意8件は `adopted-optional` でビルドする。feature はクレートのシンボル名にも影響するため、kind ごとに台帳へ記録し、変えれば新しいリリースになる。
- **パスの除去**: 作業ツリーと Cargo レジストリのパスは `source` と `registry` に置き換える。置き換え漏れがあればビルドを止める。別ディレクトリに展開したソースからも同じバイト列ができることを、下の分離試験で毎回確かめている。

## 台帳 `releases/node-releases.json`

承認済みの全 kind（現在60件）を kind 順に1件ずつ記録する。自分のクレートを持つサービスノード（現在 `text.zenzai-convert`（[説明](zenzai-convert.md#パッケージ)）、`experimental.dictionary-exact-merge`、`experimental.learning-rerank`（[説明](../wasm/learning-rerank/README.md)）、`text.dictionary-lattice`（[説明](../wasm/dictionary-lattice/README.md)）の4件）も同じ台帳に載る。

| 項目 | 意味 |
| --- | --- |
| `kind` | ノードの kind。パッケージIDは `official.<kind>` |
| `version` | パッケージの発行版（SemVer、ビルドメタデータなし）。マニフェストの `version` にそのまま入る |
| `features` | ビルドに使う feature |
| `moduleSha256` / `moduleBytes` | その kind だけの Wasm |
| `packageSha256` / `packageBytes` | 完全な DIY2NODE フレーム |

パッケージにはソースのコミットを入れない（旧共通版は `0.1.0+g<commit>` だった）。そのため、モジュールが変わらない kind は、別のコミットで作っても同じパッケージになる。コミット・ツールチェーン・CI の実行番号は索引と receipt に記録する。

- 初回の版は全件 `0.2.0`。旧共通版 `0.1.0+g…` より新しいので、本体のカタログでは同じ版の作り直しではなく更新として扱われる。移行時に再同意が要ることは変わらない（モジュールのハッシュが認可の識別に含まれるため）。移行の扱いは本体 #291 で決める。
- 公開した版の番号は再利用しない。

## 変更の手順

1. ノードを変更する。
2. `node scripts/build-node-releases.mjs --update-ledger --runtime-dll <wasmtime.dll> --probe <wasm_runtime_probe.exe>` を実行する。全 kind を作り直し、モジュールが変わった kind だけ patch 番号を1つ上げて台帳を書き換え、変わった kind の一覧を表示する。新しい kind は `--add <kind>[:feature,...]` で加え、`0.2.0` から始める。
3. 表示された一覧が意図した変更だけであることを確かめ、台帳を変更と同じ PR に入れる。共通コード・依存・ツールチェーンの更新で多数の kind が変われば、それも一覧に出る。
4. 機能や仕様の変更として利用者に見えるものは、従来どおりメンテナーの承認を得る。台帳の更新は承認の代わりにならない。

## 検査（CI）

[Windows CI](../.github/workflows/node-contracts.yml) は次を行い、`node-releases-<完全SHA>` を保存する。

- 全 kind を作り直し、モジュール・パッケージのハッシュが台帳と1バイトでも違えば失敗する（台帳の更新忘れを止める）。
- [生成ツール](../dev/official-packages.rs) の `--independent` モードが、登録済み定義と凍結済みの[一覧](legacy-node-inventory.json)を照合してパッケージと索引 `node-release-index.json`（formatVersion 2）を作る。既存出力の上書きはしない。
- AppContainer と Job の中で各モジュールを実際に動かし、自分の kind の定義がパッケージと一致すること、既定設定が通ること、ほかの55件の kind を `unknown-kind` で断ることを確かめる（現在3,192回の問い合わせ）。
- 能力を要求するのは `text.dictionary-exact` と `text.dictionary-lattice`（どちらも `dictionary.read`）、`text.zenzai-convert`（`inference.use`）だけで、ほかは何も要求しないことを確かめる。
- `text.dictionary-lattice` の索引を作る Wasm と引く Wasm はパッケージではないので、`releases/companions.json` のハッシュと照合し、`node-releases.companions/` に置く。
- **分離試験**: コミットしたソースを別ディレクトリに展開し、`experimental.text-trim` のエラー文言を変え、ディスパッチ表の先頭に kind を1つ足してから4件を作り直す。`text-trim` だけが変わり、`demo.identity`・`text.romaji-to-hiragana`・`experimental.text-regex-replace` は台帳と同じバイト列になることを確かめる。
- 結果は `node-releases.build-receipt.json` に記録する（ツールチェーン、台帳・索引・生成ツール・Wasmtime のハッシュ、試験の件数と結果）。

## 移行対象の対応

| 旧配布 | 件数 | 旧パッケージ | 新パッケージ |
| --- | --- | --- | --- |
| 既定同梱（公式） | 48 | `official.<kind>`、`0.1.0+g<commit>`、共通 Wasm 1個 | `official.<kind>`、`0.2.0`、kind ごとの Wasm |
| 承認済み任意 | 8 | `official.<kind>`、`0.1.0+g<commit>`、任意用の共通 Wasm 1個 | `official.<kind>`、`0.2.0`、kind ごとの Wasm（`adopted-optional`） |

kind・ノード定義・ポート・設定スキーマ・既定値・能力の要求は変えない。旧共通版の生成（`build-official-packages.ps1`・`build-optional-packages.ps1`）は、本体が移行を終えるまで回帰基準として残す。同梱するか任意にするかは本体の同梱リストが決める（本体 #291・#292）。

## 未検証・残り

- 本体の実 Host・Editor・TSF での導入と実行は、本体 #291 で検証する。
- kind ごとの Wasm で、旧共通版の固定公式経路（大規模辞書の4段）と同等であることの証明は、本体側の作業として残る。
- 異なるマシンでも同じバイト列が再現されることは、別ディレクトリへの展開では確かめている。ツールチェーンの版が変われば全 kind が変わる。
