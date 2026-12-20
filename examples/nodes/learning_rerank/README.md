# 学習による並べ替え（opt-in）

`experimental.learning-rerank@1` / `LearningRerank`。本体 DIY_IME #416（辞書学習）、作業 Issue #173。

本体の「学習の照会」（`learn.lookup`）が返す「表記ごとの確定回数」を使い、今の候補のうち確定したことのある表記を前へ出す。

- 入力 `candidates`（ja / Choice、必須）、`learned`（ja / Choice、任意。スコア＝確定回数）。出力 `out`（ja / Choice）。設定は `{}` だけ。
- 確定した表記を回数の多い順（同数は元の順）に前へ。残りは元の順。
- `learned` が未接続・NoOutput・空なら候補をそのまま返す（学習がオフでも順位を変えない）。
- 照会結果にあっても候補にない表記は足さない。候補の重複は最初の1つだけを前へ出し、照会結果の重複は最初の回数だけを使う。正の有限数でない回数は無視する。
- 候補のどれかにスコアがあれば、前へ出した候補のスコアを「元の最大スコア＋回数」にする（後段の候補選択も同じ順になる）。どれにもなければスコアを付けない。足して有限にならないときは元のスコアのまま。
- **手動の調整（本体 #419、0.2.1 から）**：任意の入力 `weights`（ja / Choice、スコア＝重み、正で前・負で後ろ）と `suppressed`（ja / Choice、出さない表記）。本体の「個人辞書の調整」（`personal.adjust`）とつなぐ。
  - 優先は 抑制 ＞ 手動の重み ＞ 学習。`suppressed` の表記は、回数や重みがあっても（候補の重複もすべて）外す。
  - 並びは「重みの大きい順 → 回数の多い順 → 元の順」。重み 0・非有限は無視。
  - 重みが1つでもあれば、前に出た候補のスコアを「元の最大スコア＋（後ろからの順番）」、負の重みで後ろへ回した候補を「元の最小スコア−（前からの順番）」にする。重みがなければ上の規則のまま。
- `candidates` が NoOutput なら NoOutput。Choice 以外は `invalid-root`、不正な Packet は `invalid-packet`。

つなぎ方の例（本体の構成）：

```text
辞書 ─┬→ 学習の照会(candidates) ─→ 並べ替え(learned)
      ├→ 個人辞書の調整(candidates) ─→ 並べ替え(weights, suppressed)
      └──────────────────────────→ 並べ替え(candidates) → 候補選択 → … / IME出力(candidates)
```

検査: `cargo test --features opt-in-nodes --test nodes_learning_rerank`（契約例 `contract.json` を含む）。

戻し方: 対象 PR を revert し、このノードを使う構成を先に外す。
