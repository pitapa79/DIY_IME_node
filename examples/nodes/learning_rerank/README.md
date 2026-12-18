# 学習による並べ替え（opt-in）

`experimental.learning-rerank@1` / `LearningRerank`。本体 DIY_IME #416（辞書学習）、作業 Issue #173。

本体の「学習の照会」（`learn.lookup`）が返す「表記ごとの確定回数」を使い、今の候補のうち確定したことのある表記を前へ出す。

- 入力 `candidates`（ja / Choice、必須）、`learned`（ja / Choice、任意。スコア＝確定回数）。出力 `out`（ja / Choice）。設定は `{}` だけ。
- 確定した表記を回数の多い順（同数は元の順）に前へ。残りは元の順。
- `learned` が未接続・NoOutput・空なら候補をそのまま返す（学習がオフでも順位を変えない）。
- 照会結果にあっても候補にない表記は足さない。候補の重複は最初の1つだけを前へ出し、照会結果の重複は最初の回数だけを使う。正の有限数でない回数は無視する。
- 候補のどれかにスコアがあれば、前へ出した候補のスコアを「元の最大スコア＋回数」にする（後段の候補選択も同じ順になる）。どれにもなければスコアを付けない。足して有限にならないときは元のスコアのまま。
- `candidates` が NoOutput なら NoOutput。Choice 以外は `invalid-root`、不正な Packet は `invalid-packet`。

つなぎ方の例（本体の構成）：

```text
辞書 ─┬→ 学習の照会(candidates) ─→ 並べ替え(learned)
      └──────────────────────────→ 並べ替え(candidates) → 候補選択 → … / IME出力(candidates)
```

検査: `cargo test --features opt-in-nodes --test nodes_learning_rerank`（契約例 `contract.json` を含む）。

戻し方: 対象 PR を revert し、このノードを使う構成を先に外す。
