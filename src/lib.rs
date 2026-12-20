//! Official processing Nodes. Core/OS input and output adapters belong to the Host.
pub use diy_ime2_runtime::*;
pub mod compat;
pub mod nodes;

#[cfg(feature = "adopted-optional")]
pub mod opt_in;
use node::{CoreError, Registry};
/// Register only the 48 previously registered non-system implementations.
/// The two prototypes remain opt-in.
pub fn register_nodes(r: &mut Registry) -> Result<(), CoreError> {
    r.register(compat::demo::Identity)?;
    r.register(compat::demo::Uppercase)?;
    r.register(compat::demo::SelectText)?;
    r.register(compat::demo::Branch)?;
    r.register(compat::initial_e2e::RomajiToHiragana)?;
    r.register(compat::initial_e2e::Segment)?;
    r.register(compat::initial_e2e::KanaKanjiCandidates)?;
    r.register(compat::initial_e2e::SelectCandidates)?;
    r.register(compat::initial_e2e::Stringify)?;
    r.register(nodes::romaji::RomajiToHiragana)?;
    r.register(nodes::stringify::Stringify)?;
    r.register(nodes::candidate_selection::SelectCandidates)?;
    r.register(nodes::dictionary_exact::DictionaryExact)?;
    nodes::experimental::register(r)
}

/// Experimental limited-data guest API, not the Core management API.
pub mod guest;

#[cfg(feature = "dictionary-artifact")]
pub mod dictionary_artifact_guest;

/// 接続モデル付き辞書の格子探索（本体 #424）。register_nodes には入れず、
/// 独立ゲスト wasm/dictionary-lattice からだけ使う。
/// （src/nodes/mod.rs は移行元と同じであることを検査しているので、ここで宣言する。）
#[cfg(any(feature = "dictionary-lattice", test))]
#[path = "nodes/dictionary_lattice/mod.rs"]
pub mod dictionary_lattice;
#[cfg(feature = "dictionary-lattice")]
pub mod dictionary_lattice_guest;

/// 学習による並べ替え（本体 #416）。独立ゲスト wasm/learning-rerank で配布し、
/// register_nodes には入れない。既定の種類別ビルドや他のサービスノードの Wasm を
/// 変えないよう、専用の機能 learning-rerank と開発用 opt-in-nodes でだけ作る。
/// （src/nodes/mod.rs は移行元と同じであることを検査しているので、ここで宣言する。）
#[cfg(any(feature = "learning-rerank", feature = "opt-in-nodes"))]
#[path = "nodes/learning_rerank/mod.rs"]
pub mod learning_rerank;
