//! Guest dispatch table for independent per-kind releases. A per-kind build
//! (`--cfg diyime_select --cfg diyime_kind="<kind>"`) compiles only the selected
//! arm. It lives in its own file so that adding a Node shifts no source
//! location elsewhere. The default build keeps the original table in guest.rs;
//! a test keeps both tables equal.
use super::{CoreError, Node};

/// Builds the guest dispatch and, for tests, the list of kinds it serves.
macro_rules! dispatch {
    ($($(#[$attr:meta])* $kind:literal => $node:path,)*) => {
        pub(super) fn make_node(kind: &str, version: u32) -> Result<Box<dyn Node>, CoreError> {
            match (kind, version) {
                $(
                    $(#[$attr])*
                    #[cfg(any(not(diyime_select), diyime_kind = $kind))]
                    ($kind, 1) => Ok(Box::new($node)),
                )*
                _ => Err(CoreError::new(
                    "unknown-kind",
                    "guest Node kind/version is not registered",
                )),
            }
        }
        #[cfg(test)]
        pub(super) const KINDS: &[&str] = &[$($(#[$attr])* $kind,)*];
    };
}

dispatch! {
    "demo.branch" => crate::compat::demo::Branch,
    "demo.identity" => crate::compat::demo::Identity,
    "demo.select-text" => crate::compat::demo::SelectText,
    "demo.uppercase" => crate::compat::demo::Uppercase,
    "e2e.kana-kanji" => crate::compat::initial_e2e::KanaKanjiCandidates,
    "e2e.romaji-to-hiragana" => crate::compat::initial_e2e::RomajiToHiragana,
    "e2e.segment" => crate::compat::initial_e2e::Segment,
    "e2e.select-candidates" => crate::compat::initial_e2e::SelectCandidates,
    "e2e.stringify" => crate::compat::initial_e2e::Stringify,
    "experimental.ascii-width" => crate::nodes::ascii_width::AsciiWidth,
    "experimental.character-filter" => crate::nodes::character_filter::CharacterFilter,
    "experimental.choice-build" => crate::nodes::choice_build::ChoiceBuild,
    "experimental.choice-deduplicate" => crate::nodes::choice_deduplicate::ChoiceDeduplicate,
    "experimental.choice-extract" => crate::nodes::choice_extract::ChoiceExtract,
    "experimental.choice-limit" => crate::nodes::choice_limit::ChoiceLimit,
    "experimental.choice-merge" => crate::nodes::choice_merge::ChoiceMerge,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.choice-random-select" => crate::opt_in::choice_random_select::ChoiceRandomSelect,
    "experimental.choice-remove" => crate::nodes::choice_remove::ChoiceRemove,
    "experimental.choice-sort" => crate::nodes::choice_sort::ChoiceSort,
    "experimental.choice-threshold" => crate::nodes::choice_threshold::ChoiceThreshold,
    "experimental.choice-top-n" => crate::nodes::choice_top_n::ChoiceTopN,
    #[cfg(feature = "adopted-optional")]
    "experimental.flow-branch" => crate::opt_in::flow_branch::FlowBranch,
    "experimental.hiragana-katakana" => crate::nodes::hiragana_katakana::HiraganaKatakana,
    "experimental.japanese-punctuation" => crate::nodes::japanese_punctuation::JapanesePunctuation,
    "experimental.json-escape" => crate::nodes::json_escape::JsonEscape,
    "experimental.katakana-hiragana" => crate::nodes::katakana_hiragana::KatakanaHiragana,
    "experimental.line-endings" => crate::nodes::line_endings::LineEndings,
    "experimental.packet-depth-limit" => crate::nodes::packet_depth_limit::PacketDepthLimit,
    "experimental.packet-passthrough" => crate::nodes::packet_passthrough::PacketPassthrough,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.packet-validate-constraints" => crate::opt_in::packet_validate_constraints::PacketValidateConstraints,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.packet-test-data" => crate::opt_in::packet_test_data::PacketTestData,
    "experimental.packet-rebuild" => crate::nodes::packet_rebuild::PacketRebuild,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.paragraph-split" => crate::opt_in::paragraph_split::ParagraphSplit,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.score-format" => crate::opt_in::score_format::ScoreFormat,
    "experimental.score-add" => crate::nodes::score_add::ScoreAdd,
    "experimental.score-multiply" => crate::nodes::score_multiply::ScoreMultiply,
    "experimental.score-normalize" => crate::nodes::score_normalize::ScoreNormalize,
    "experimental.score-set" => crate::nodes::score_set::ScoreSet,
    "experimental.sentence-split" => crate::nodes::sentence_split::SentenceSplit,
    "experimental.sequence-build" => crate::nodes::sequence_build::SequenceBuild,
    "experimental.sequence-extract" => crate::nodes::sequence_extract::SequenceExtract,
    "experimental.text-case" => crate::nodes::text_case::TextCase,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-kana-width" => crate::opt_in::text_kana_width::TextKanaWidth,
    #[cfg(feature = "adopted-optional")]
    "experimental.flow-input-select" => crate::opt_in::flow_input_select::FlowInputSelect,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.learning-rerank" => crate::opt_in::learning_rerank::LearningRerank,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.packet-compare" => crate::opt_in::packet_compare::PacketCompare,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.score-combine" => crate::opt_in::score_combine::ScoreCombine,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-snippet-expand" => crate::opt_in::text_snippet_expand::TextSnippetExpand,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-prompt-build" => crate::opt_in::text_prompt_build::TextPromptBuild,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-similarity" => crate::opt_in::text_similarity::TextSimilarity,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-compare" => crate::opt_in::text_compare::TextCompare,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-skk-dictionary" => crate::opt_in::text_skk_dictionary::TextSkkDictionary,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-jis-kana" => crate::opt_in::text_jis_kana::TextJisKana,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-symbol-notation" => crate::opt_in::text_symbol_notation::TextSymbolNotation,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-kanji-variants" => crate::opt_in::text_kanji_variants::TextKanjiVariants,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-kanji-form" => crate::opt_in::text_kanji_form::TextKanjiForm,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-quantity-format" => crate::opt_in::text_quantity_format::TextQuantityFormat,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-language-detect" => crate::opt_in::text_language_detect::TextLanguageDetect,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-date-format" => crate::opt_in::text_date_format::TextDateFormat,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-dictionary-fuzzy" => crate::opt_in::dictionary_fuzzy::DictionaryFuzzy,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-dictionary-prefix" => crate::opt_in::dictionary_prefix::DictionaryPrefix,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-dictionary-reverse" => crate::opt_in::dictionary_reverse::DictionaryReverse,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-dictionary-segment" => crate::opt_in::dictionary_segment::DictionarySegment,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-dictionary-suffix" => crate::opt_in::dictionary_suffix::DictionarySuffix,
    "experimental.text-concat" => crate::nodes::text_concat::TextConcat,
    "experimental.text-extract" => crate::nodes::text_extract::TextExtract,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-hiragana-to-romaji" => crate::opt_in::text_hiragana_to_romaji::TextHiraganaToRomaji,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-length" => crate::opt_in::text_length::TextLength,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-mapping" => crate::opt_in::text_mapping::TextMapping,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-number-notation" => crate::opt_in::text_number_notation::TextNumberNotation,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-number-unit-extract" => crate::opt_in::text_number_unit_extract::TextNumberUnitExtract,
    "experimental.text-prefix" => crate::nodes::text_prefix::TextPrefix,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-regex-replace" => crate::opt_in::text_regex_replace::TextRegexReplace,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-regex-search" => crate::opt_in::text_regex_search::TextRegexSearch,
    "experimental.text-replace" => crate::nodes::text_replace::TextReplace,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-script-classify" => crate::opt_in::text_script_classify::TextScriptClassify,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-script-split" => crate::opt_in::text_script_split::TextScriptSplit,
    "experimental.text-split" => crate::nodes::text_split::TextSplit,
    "experimental.text-suffix" => crate::nodes::text_suffix::TextSuffix,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-time-format" => crate::opt_in::text_time_format::TextTimeFormat,
    "experimental.text-trim" => crate::nodes::text_trim::TextTrim,
    #[cfg(feature = "adopted-optional")]
    "experimental.text-unicode-normalize" => crate::opt_in::text_unicode_normalize::TextUnicodeNormalize,
    #[cfg(feature = "opt-in-nodes")]
    "experimental.text-unit-notation" => crate::opt_in::text_unit_notation::TextUnitNotation,
    "experimental.whitespace-collapse" => crate::nodes::whitespace_collapse::WhitespaceCollapse,
    "text.dictionary-exact" => crate::nodes::dictionary_exact::DictionaryExact,
    "text.romaji-to-hiragana" => crate::nodes::romaji::RomajiToHiragana,
    "text.select-candidates" => crate::nodes::candidate_selection::SelectCandidates,
    "text.stringify" => crate::nodes::stringify::Stringify,
}

#[cfg(test)]
mod tests {
    use super::KINDS;
    use crate::node::Registry;

    /// The per-kind table serves every registered kind, and wherever the frozen
    /// default table in guest.rs serves a kind, both create the same Node.
    #[test]
    fn per_kind_table_matches_the_default_dispatch() {
        let mut registry = Registry::new();
        crate::register_nodes(&mut registry).unwrap();
        #[cfg(feature = "opt-in-nodes")]
        crate::opt_in::register(&mut registry).unwrap();
        #[cfg(all(feature = "adopted-optional", not(feature = "opt-in-nodes")))]
        crate::opt_in::register_adopted(&mut registry).unwrap();
        for definition in registry.definitions() {
            assert!(
                KINDS.contains(&definition.kind.as_str()),
                "{}",
                definition.kind
            );
        }
        for kind in KINDS {
            let selected = super::make_node(kind, 1).unwrap().definition();
            assert_eq!(selected.kind, *kind);
            if let Ok(default) = super::super::make_node(kind, 1) {
                let json = |d| serde_json::to_value(d).unwrap();
                assert_eq!(json(default.definition()), json(selected), "{kind}");
            }
            assert!(super::make_node(kind, 2).is_err());
        }
        assert!(super::make_node("unknown.kind", 1).is_err());
    }
}
