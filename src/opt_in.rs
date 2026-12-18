//! Optional processing nodes and the broader development registry.
use crate::node::{CoreError, Registry};

#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/choice_random_select/mod.rs"]
pub mod choice_random_select;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/dictionary_fuzzy/mod.rs"]
pub mod dictionary_fuzzy;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/dictionary_prefix/mod.rs"]
pub mod dictionary_prefix;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/dictionary_reverse/mod.rs"]
pub mod dictionary_reverse;
#[cfg(feature = "opt-in-nodes")]
pub use crate::nodes::paragraph_split;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/dictionary_segment/mod.rs"]
pub mod dictionary_segment;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/dictionary_suffix/mod.rs"]
pub mod dictionary_suffix;
#[path = "nodes/flow_branch/mod.rs"]
pub mod flow_branch;
#[path = "nodes/flow_input_select/mod.rs"]
pub mod flow_input_select;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/learning_rerank/mod.rs"]
pub mod learning_rerank;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/packet_compare/mod.rs"]
pub mod packet_compare;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/packet_test_data/mod.rs"]
pub mod packet_test_data;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/packet_validate_constraints/mod.rs"]
pub mod packet_validate_constraints;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/score_combine/mod.rs"]
pub mod score_combine;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/score_format/mod.rs"]
pub mod score_format;
#[path = "nodes/text_compare/mod.rs"]
pub mod text_compare;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_date_format/mod.rs"]
pub mod text_date_format;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_hiragana_to_romaji/mod.rs"]
pub mod text_hiragana_to_romaji;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_jis_kana/mod.rs"]
pub mod text_jis_kana;
#[path = "nodes/text_kana_width/mod.rs"]
pub mod text_kana_width;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_kanji_form/mod.rs"]
pub mod text_kanji_form;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_kanji_variants/mod.rs"]
pub mod text_kanji_variants;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_language_detect/mod.rs"]
pub mod text_language_detect;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_length/mod.rs"]
pub mod text_length;
#[path = "nodes/text_mapping/mod.rs"]
pub mod text_mapping;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_number_notation/mod.rs"]
pub mod text_number_notation;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_number_unit_extract/mod.rs"]
pub mod text_number_unit_extract;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_prompt_build/mod.rs"]
pub mod text_prompt_build;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_quantity_format/mod.rs"]
pub mod text_quantity_format;
#[path = "nodes/text_regex_replace/mod.rs"]
pub mod text_regex_replace;
#[path = "nodes/text_regex_search/mod.rs"]
pub mod text_regex_search;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_script_classify/mod.rs"]
pub mod text_script_classify;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_script_split/mod.rs"]
pub mod text_script_split;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_similarity/mod.rs"]
pub mod text_similarity;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_skk_dictionary/mod.rs"]
pub mod text_skk_dictionary;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_snippet_expand/mod.rs"]
pub mod text_snippet_expand;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_symbol_notation/mod.rs"]
pub mod text_symbol_notation;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_time_format/mod.rs"]
pub mod text_time_format;
#[path = "nodes/text_unicode_normalize/mod.rs"]
pub mod text_unicode_normalize;
#[cfg(feature = "opt-in-nodes")]
#[path = "nodes/text_unit_notation/mod.rs"]
pub mod text_unit_notation;

/// Register the eight nodes approved for separate product distribution.
pub fn register_adopted(registry: &mut Registry) -> Result<(), CoreError> {
    registry.register(text_unicode_normalize::TextUnicodeNormalize)?;
    registry.register(text_compare::TextCompare)?;
    registry.register(text_regex_replace::TextRegexReplace)?;
    registry.register(text_regex_search::TextRegexSearch)?;
    registry.register(text_mapping::TextMapping)?;
    registry.register(text_kana_width::TextKanaWidth)?;
    registry.register(flow_input_select::FlowInputSelect)?;
    registry.register(flow_branch::FlowBranch)?;
    Ok(())
}

/// Register all opt-in nodes in a development registry.
#[cfg(feature = "opt-in-nodes")]
pub fn register(registry: &mut Registry) -> Result<(), CoreError> {
    register_adopted(registry)?;
    registry.register(dictionary_prefix::DictionaryPrefix)?;
    registry.register(dictionary_reverse::DictionaryReverse)?;
    registry.register(text_similarity::TextSimilarity)?;
    registry.register(text_prompt_build::TextPromptBuild)?;
    registry.register(text_snippet_expand::TextSnippetExpand)?;
    registry.register(score_combine::ScoreCombine)?;
    registry.register(packet_compare::PacketCompare)?;
    registry.register(dictionary_segment::DictionarySegment)?;
    registry.register(dictionary_suffix::DictionarySuffix)?;
    registry.register(dictionary_fuzzy::DictionaryFuzzy)?;
    registry.register(text_skk_dictionary::TextSkkDictionary)?;
    registry.register(text_jis_kana::TextJisKana)?;
    registry.register(text_symbol_notation::TextSymbolNotation)?;
    registry.register(text_kanji_variants::TextKanjiVariants)?;
    registry.register(text_kanji_form::TextKanjiForm)?;
    registry.register(paragraph_split::ParagraphSplit)?;
    registry.register(text_quantity_format::TextQuantityFormat)?;
    registry.register(text_language_detect::TextLanguageDetect)?;
    registry.register(choice_random_select::ChoiceRandomSelect)?;
    registry.register(packet_validate_constraints::PacketValidateConstraints)?;
    registry.register(score_format::ScoreFormat)?;
    registry.register(packet_test_data::PacketTestData)?;
    registry.register(text_hiragana_to_romaji::TextHiraganaToRomaji)?;
    registry.register(text_number_notation::TextNumberNotation)?;
    registry.register(text_date_format::TextDateFormat)?;
    registry.register(text_time_format::TextTimeFormat)?;
    registry.register(text_unit_notation::TextUnitNotation)?;
    registry.register(text_length::TextLength)?;
    registry.register(text_script_classify::TextScriptClassify)?;
    registry.register(text_script_split::TextScriptSplit)?;
    registry.register(text_number_unit_extract::TextNumberUnitExtract)?;
    registry.register(learning_rerank::LearningRerank)
}
