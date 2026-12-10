//! berry-ucd —— Unicode 字符数据库 18.0.0 的属性表与建在表上的派生算法（i18n-a11y 总体设计第二节
//! 条款 3 数据面首刀：`.agents/plans/i18n-a11y/design.md`；范围与数据源见
//! [架构决策 #108](../../../docs/架构决策.md)）。
//!
//! ## 数据从哪来
//!
//! 入库原包 `UCD-18.0.0.zip`（unicode.org 发布，不改一字，许可见同目录 `LICENSE-UNICODE.txt`）；
//! 宿主端生成器 `tools/genucd.py` 读它烘出 `tables/*.bin` 与生成物 [`tables`]，随源入册、带漂移守卫
//! （`python3 tools/genucd.py --check`，挂 just `test-host`）。编进镜像的只有生成物。
//!
//! ## 给什么
//!
//! - 属性查表：[`bidi_class`]、[`general_category`]、[`ccc`]、[`script`]、[`line_break`]、[`east_asian_width`]、
//!   [`grapheme_cluster_break`]、[`word_break`]、[`joining_type`]、[`joining_group`]、[`indic_conjunct_break`]，与
//!   五个位属性（[`is_bidi_mirrored`]、[`is_composition_excluded`]、[`is_default_ignorable`]、
//!   [`is_emoji_presentation`]、[`is_extended_pictographic`]）；
//! - 简单大小写映射与规范分解（[`simple_uppercase`]、[`canonical_decomposition`]）；
//! - 接给 berry-bidi 的桥（[`bidi_props`]、[`bidi_source`]）。
//!
//! 验收 = 逐码点对原包文本的对拍（`tests/tables.rs`，每个标量值每张表都查到；代理码点不是 `char`，查表接口
//! 够不着），加官方的 `GraphemeBreakTest.txt`、`WordBreakTest.txt` 与 `NormalizationTest.txt`（`tests/conformance.rs`）。
//!
//! ## 形态
//!
//! - 建在表上的派生算法：规范化的 NFC 与 NFD（[`normalize`]）、字素簇边界（[`grapheme`]）、词边界（[`word`]）。
//!
//! 「解析器即产品」家族（berry-aiproto 同款）：零 unsafe、零 IO、零分配；`cfg_attr(not(test), no_std)`，
//! test 构建放开 std 只为测试挂具。表头与长度在编译期校验。host 测试经 justfile `test-host` 显式行跑。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[allow(dead_code)]
pub mod tables;

mod props;
mod table;

pub mod grapheme;
pub mod normalize;
pub mod word;

pub use props::{
    bidi_class, bidi_mirroring, bidi_paired_bracket, bidi_props, bidi_source, canonical_decomposition, ccc, east_asian_width,
    general_category, grapheme_cluster_break, indic_conjunct_break, is_bidi_mirrored, is_composition_excluded,
    is_default_ignorable,
    is_emoji_presentation, is_extended_pictographic, joining_group, joining_type, line_break, script,
    simple_lowercase, simple_titlecase, simple_uppercase, word_break, Decomposition,
};
pub use tables::{
    EastAsianWidth, GeneralCategory, GraphemeClusterBreak, IndicConjunctBreak, JoiningGroup, JoiningType, LineBreak, Script,
    TableEntry, WordBreak, NFD_MAX_EXPANSION, TABLES, TABLE_BYTES, UCD_ZIP_BYTES, UCD_ZIP_SHA256, UNICODE_VERSION,
};

/// 数据源的 Unicode 版本。
pub fn unicode_version() -> &'static str {
    UNICODE_VERSION
}
