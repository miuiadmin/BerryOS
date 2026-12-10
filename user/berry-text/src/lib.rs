//! berry-text：文字引擎——轮廓光栅、字形缓存、整形与排面（`plans/2026-11-18-GUI与SDK及模拟器彻底重构计划.md`
//! 第二波 G1-3、G1-4；`.agents/plans/gfx/design.md` 契约四）。
//!
//! # 边界
//!
//! - 纯库：零系统调用、零 IO。字库字节、时钟、落笔都由调用方递进来；
//! - `no_std` + `alloc`：算术全是整数定点，库不依赖浮点——沿架构决策 #51「全整数
//!   定点、无浮点」的口径；内核给用户态开着浮点，不用是取舍，不是用不了；
//! - 落笔不在本库：产出的 8 位覆盖率蒙版交给 `berry-gfx` 的 `FillMask`。
//!
//! # 模块
//!
//! - [`font`]：字库文件读取（TrueType 与 OpenType 两种轮廓、字符映射、推进量、
//!   字距、度量；自研解析，无外部依赖）；
//! - [`outline`]：点、动词与曲线平坦化（二次、三次贝塞尔 → 直线段）；
//! - [`raster`]：直线段流 → 8 位覆盖率位图（逐像素精确面积）；
//! - [`layout`]：UTF-8 文本的断行、定位与省略（中文避头尾加拉丁词不断裂）；
//! - [`cache`]：字形缓存（字形号、字号、子像素相位 → 蒙版，两板式代际淘汰）。
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cache;
pub mod font;
pub mod layout;
pub mod outline;
pub mod raster;

mod reader;
