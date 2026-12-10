//! 时区表构建器（宿主出表件，特性 `bake`）——i18n-a11y 总体设计第一节建造清单的「时区表构建器
//! 首刀」：把 IANA 时区数据的 TZif 形读进来、写出读面的 v1 布局，读写单源互为镜像。
//!
//! - [`tar`]：入库快照 `tzdata-<版本>.tar` 的读法（USTAR，只用标准 512 字节头）。
//! - [`tzif`]：一个 TZif 文件 → [`RawZone`]（1970 年起的跳变、类型、首前类型、脚部规则串）。
//! - [`emit`]：一组 `RawZone` → 读面的字节。读面（[`crate::Tzdb::parse`]）把产物读回来逐字段
//!   相等，是 `tests/bake.rs` 的第一条钉。
//!
//! 这一模块用 std（出表件只在宿主上跑）；客机那一侧只编读面。

use core::fmt;

pub mod emit;
pub mod tar;
pub mod tzif;

pub use emit::emit;
pub use tar::Tar;
pub use tzif::{parse_tzif, RawZone};

/// 构建器的那一半失败。都是「这份输入不合形」，带不上任何部分结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BakeError {
    /// tar 形不对：长度不是 512 的整倍数、头部残缺、八进制长度坏了、没有收尾块、成员越界。
    Tar,
    /// TZif 形不对：魔数、只有 32 位数据块的 v1 形、计数越界、脚部残缺。
    Tzif,
    /// 时刻或类型下标越界。
    Range,
    /// 规则串解析不了。
    Rule,
    /// 时区名空、重名，或带 NUL。
    Name,
    /// 版本串不合法（空、太长、不是 ASCII 字母数字）。
    Version,
}

impl fmt::Display for BakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            BakeError::Tar => "tar 形不对",
            BakeError::Tzif => "TZif 形不对",
            BakeError::Range => "时刻或类型下标越界",
            BakeError::Rule => "规则串解析不了",
            BakeError::Name => "时区名不合法",
            BakeError::Version => "版本串不合法",
        };
        f.write_str(s)
    }
}

pub type BakeResult<T> = Result<T, BakeError>;
