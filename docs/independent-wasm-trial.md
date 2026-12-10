# 独立 Wasm パッケージの試作

> **完了（記録）**: 本体 #290（PR #296）の比較でノード別Wasmが選ばれ、製品用の生成は[独立リリース](independent-node-releases.md)に移った。試作の生成スクリプト `scripts/probe-independent-packages.mjs` は、ソースのディスパッチ表を書き換える方式だったため削除した（コミット `a453ca2` の履歴に残る）。CI での試作の生成も終了した。

[Node #135](https://github.com/pitapa79/DIY_IME_node/issues/135) は、本体の[設計](https://github.com/pitapa79/DIY_IME/blob/main/docs/independent-node-distribution-design.md)に従い、同一ソースの共通モジュール、機能別パック、ノード別モジュールを、本体の比較用に作る。

- 共通版には既存の `adopted-optional` ビルドを使う。機能別版の基本操作、かな・辞書、任意配布の各パックと、同じ10 kind のノード別版を作る。
- 試作の Cargo は固定コミットのアーカイブで動く。試作ごとにアーカイブのゲストディスパッチの対象だけを絞る。同じ ABI・処理実装を使い、作業ツリー内の製品ソースと48件・8件・辞書コンパニオンの生成経路を共用しない。
- 先に生成・検証した製品パッケージからマニフェストを取得し、試験 Wasm のダイジェストの欄だけを置換して DIY2NODE を再構成する。ノード定義中の `0.0` などの JSON 数値表現を保存する。実隔離で対象の定義と既定設定を照合し、対象外 kind の拒否を確認する。既存の Node/SDK、実Wasm、取消/実終了、大規模辞書コンパニオンの検査も同じCIで実施する。
- `demo.identity` の独立した再生成、試験用エラー文言の変更によるWasm差し替え、`demo.uppercase` の追加、無関係な `text.romaji-to-hiragana` の再生成を比較する。ハッシュ・サイズ・ビルド所要時間と隔離で検証した定義の出自を `trial-index.json` に記録する。保存許可を含む実Hostの評価は [本体 #290](https://github.com/pitapa79/DIY_IME/issues/290) で行う。

Windows の Node contracts CI は公式・任意生成と同じ SHA、Rust 1.90.0、Wasmtime 50.0.1 で試作を起動し、成功した場合は `independent-wasm-trial-<完全SHA>` を保存する。ローカルで再現する場合も、同じ作業ツリーの公式・任意ビルドを先に `-Isolated` 付きで実行し、`DIYIME2_WASM_PROBE` と `DIYIME2_ISOLATION_PROBE` にその実行ファイルの絶対パスを設定する。実行コマンドとツールのパスは [Windows CI](../.github/workflows/node-contracts.yml) に固定している。出力は未使用の `target/` 配下を指定する。通知は任意版の検証済みの依存ライセンス一式から取り込む。

発行版と既存同梱・任意の選択は製品用生成側で管理する。試験版は別のデータルートへの明示的な実験取込に使用する。
