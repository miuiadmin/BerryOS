//! berry-bidi —— Unicode 双向算法（UAX #9）的段落级纯函数实现（i18n-a11y 总体设计第二节
//! 条款 2 的双向算法核首刀：`.agents/plans/i18n-a11y/design.md`）。范围与验收门见
//! [架构决策 #108](../../../docs/架构决策.md)。
//!
//! ## 做什么
//!
//! - [`resolve`]：一个段落的嵌入级——P2、P3 定段落级，X1 到 X10、W1 到 W7、N0 到 N2、I1、I2
//!   定每个字符的级。
//! - [`reorder`]：一行的视觉次序（L1、L2）；[`line_levels`]：L1 之后这一行每个字符的级。
//! - [`visual_runs`]：排字要的形态——视觉次序上逻辑连续、同级的字符段。
//! - [`logical`]：逻辑边解析成物理左右，坐标水平镜像。
//!
//! 不做的：段落切分（P1，调用方按段落分隔符切）、字形镜像与数序（L3、L4，排字时按级的奇偶做）、
//! 字体整形。L3 要的镜像配对在数据面（`berry-ucd`）。
//!
//! ## 怎么用
//!
//! 算法不认字符数据库：每个字符的类别与配对括号经 [`PropSource`] 逐个问（数据面的实现在 `berry-ucd`），
//! 结果写进调用方递来的数组。零分配，暂存区也由调用方出——[`scratch_words`] 给出字数：
//!
//! ```
//! use berry_bidi::{fill_from_str, resolve, scratch_words, BidiClass, CharProps, ParaDir, VisualRun, visual_runs};
//!
//! # fn main() -> Result<(), berry_bidi::Error> {
//! // 例子里只分三类：希伯来字母右到左，空格是空白，其余左到右。
//! let mut source = |c: char| match c {
//!     '\u{5D0}'..='\u{5EA}' => CharProps::new(c, BidiClass::R),
//!     ' ' => CharProps::new(c, BidiClass::WS),
//!     _ => CharProps::new(c, BidiClass::L),
//! };
//! let text = "\u{5D0} abc \u{5D0}";
//! let mut props = [CharProps::new(' ', BidiClass::L); 8];
//! let n = fill_from_str(text, &mut source, &mut props)?;
//! let mut levels = [0u8; 8];
//! let mut scratch = [0u32; scratch_words(8)];
//! let para_level = resolve(&props[..n], ParaDir::Auto, &mut levels, &mut scratch)?;
//! assert_eq!(para_level, 1); // 首强字符是希伯来字母：右到左的段落
//! let mut order = [0u32; 8];
//! let mut runs = [VisualRun { start: 0, len: 0, level: 0 }; 8];
//! let count = visual_runs(&levels[..n], &props[..n], para_level, 0..n, &mut runs, &mut order)?;
//! // 视觉次序从左到右：最右边的希伯来字母、空格、拉丁词（左到右的一整段）、空格、最左边的希伯来字母。
//! assert_eq!(
//!     &runs[..count],
//!     [
//!         VisualRun { start: 5, len: 2, level: 1 },
//!         VisualRun { start: 2, len: 3, level: 2 },
//!         VisualRun { start: 0, len: 2, level: 1 },
//!     ]
//! );
//! # Ok(())
//! # }
//! ```
//!
//! ## 形态
//!
//! 「解析器即产品」家族（berry-aiproto 同款）：零 unsafe、零依赖、零 IO、零分配；
//! `cfg_attr(not(test), no_std)`，test 构建放开 std 只为测试挂具。验收 = Unicode 官方的
//! `BidiTest.txt` 与 `BidiCharacterTest.txt` 全过（`tests/conformance.rs`，从入库的
//! `UCD.zip` 原包里读；类别与括号表由测试自己从原包文本里解析，不经过生成物）。
//! host 测试经 justfile `test-host` 显式行跑。
//!
//! 一个段落至多 [`MAX_PARAGRAPH`] 个字符，超了 [`resolve`] 与重排三个入口都返 [`Error::TooLong`]；缓冲短了返
//! [`Error::BufferLen`]、[`Error::ScratchLen`]。段落里除了段末还有段落分隔符，[`resolve`] 返
//! [`Error::ParagraphSeparator`]（切段归调用方）。范围倒置、缓冲在最小值上下浮动这类实参只返错，不 panic。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod class;
pub mod logical;
pub mod order;
pub mod resolve;

pub use class::{BidiClass, Bracket, CharProps, PropSource};
pub use order::{line_levels, reorder, visual_runs, VisualRun};
pub use resolve::{fill_from_str, resolve, scratch_words, Error, ParaDir, MAX_DEPTH, MAX_PARAGRAPH, REMOVED};
