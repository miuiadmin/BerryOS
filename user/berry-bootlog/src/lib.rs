//! 开机滚日志文字面的纯函数面（契约 §8 verbose 一条；设计稿
//! design-verbose-plumbing-v2 §3.2 到 §3.4）。guifbd 的 bootlog 面与将来的
//! consoled 共用：喂环字节（`0x84 op=5` / op=8 跟随读的增量、fbinfo 页里的装载器日志），
//! 产出定长行环与每轮脏行区间。渲染不在这里——[`Face::row`] 交出格元编码与
//! 宽字位图，由调用方 blit（ASCII 走 berry-fbcon 的字形，非 ASCII 走本 crate 的
//! [`cjk16`]）。库本体 no_std 加 alloc（行环在堆上）；host `cargo test` 放开 std。
//!
//! 四个手写模块加一个生成件：
//!
//! - [`level`]：五级级别表（表驱动、判据是行形；Warn 由文本推出）。
//! - [`line`]：定长行（192 B）、行环（512 行约 96 KiB）、版式几何。
//! - [`glyph`]：非 ASCII 码点查表（升序二分）与格元解码；[`cjk16`] 是它的常量表。
//! - [`utf8`]：UTF-8 解码（非法序列按最大子段一替换符）。
//! - [`face`]：跟随解析（切行、丢回车、半行续拼、硬切）、折行、脏行输出、心跳文本。
//! - [`follow`]：`0x84 op=5` 回包头形制与「两段按 CPU 序喂面」的合并。
//! - [`follow_v2`]：`0x84 op=8` 回包头形制与「16 段按 CPU 序喂面」的合并。
//!
//! 跟随解析的约定（设计稿 §3.2 尾窗与半行）：读者与写者并发最坏读到半行，
//! [`Face::feed`] 只把到 `\n` 为止的内容当行，半行留在 `part` 等下一轮续拼。
//! 降级面：畸形几何 [`Face::new`] 返 `None`；环字节里任何非法输入只画出占位框，
//! 不 panic、不死机。
//!
//! 接线速览（guifbd 侧）：
//!
//! - 列数行数：[`Layout::for_screen`] 从屏宽高算（1088×1920 → 134 列 × 119 行），
//!   [`Face::for_layout`] 取它建面（环容量 [`DEFAULT_CAP`]）；`Face` 本体
//!   `Box::leak` 常驻，分配次序在带缓存之后。
//! - 每轮：`let d = face.feed(&bytes)`；`d.scrolled > 0` 则整屏 memmove
//!   `d.scrolled × 16` 像素再 blit 整幅；否则只 blit `d.dirty()` 的行带。
//! - op=5 回包：`follow::feed_follow(&mut face, &buf)` 一次解头、两段喂面并合并增量；
//!   下次请求的游标取 `hdr.next_cursors()`。
//! - op=8 回包：`follow_v2::feed_follow_v2(&mut face, &buf)` 一次解 328B 头、
//!   16 段喂面并合并增量；下次请求的游标取 `hdr.next_cursors()`。
//! - 一行：`for (col, g, w) in face.row(y).glyphs()`，`col × 8` 是像素 x，
//!   [`glyph::CellGlyph`] 给位图；颜色按 `row.level()`。
//! - 停绘与心跳的时序归调用方；[`Face::last_svc`] 与 [`Face::heartbeat`] 只产文本。
#![cfg_attr(not(test), no_std)]
extern crate alloc;

pub mod cjk16;
pub mod face;
pub mod follow;
pub mod follow_v2;
pub mod glyph;
pub mod level;
pub mod line;
pub mod utf8;

pub use face::{heartbeat_text, Delta, Face, Row, CUT, SVC_NAME_MAX};
pub use follow::{feed_follow, FollowHdr, FOLLOW_HDR_BYTES};
pub use follow_v2::{feed_follow_v2, segment_v2, FollowHdrV2, FOLLOW_V2_CPUS, FOLLOW_V2_HDR_BYTES};
pub use level::Level;
pub use line::{Layout, Line, Ring, DEFAULT_CAP, LINE_BYTES, MAX_COLS};
