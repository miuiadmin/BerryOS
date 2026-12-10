//! berry-unwind —— 零分配紧凑栈展开纯核（devtools 总体设计契约二.1 首刀：
//! `.agents/plans/devtools/design.md`「废除帧指针盲猜，原生解析
//! `.eh_frame`」）。`no_std`、零堆分配、零 unsafe、零依赖：解析
//! `.eh_frame_hdr` 头与二分索引表、`.eh_frame` 的 `CIE`/`FDE` 记录与常用
//! `DW_CFA_` 指令子集，由给定 `PC` 与寄存器快照推出返回地址链。形态照
//! berry-fatfs/berry-partition「解析器即产品」：整节字节经 `&[u8]` 借入，
//! 不拷贝；`cfg_attr(not(test), no_std)`——库本体 no_std（workspace
//! none-target 全量构建可编），test 构建放开 std 仅为测试挂具。host 测试经
//! justfile test-host 显式行跑。消费面（崩溃信号处理上下文、cbox 内核
//! 采样、性能剖析中断上下文）的接线归内核面，后续刀——本刀纯新增 crate。
//!
//! ## 支持域（域外一律 loud 拒，不 panic）
//!
//! - 指针编码（[`pe`]）：格式认 `absptr`、`uleb128`、`sleb128`、`udataN`、
//!   `sdataN`（N = 2、4、8），应用部认「无」「`pcrel`」与 `.eh_frame_hdr`
//!   里的 `datarel`（基是本节地址；FDE 里没有这个基，按不支持拒）；
//!   `textrel`、`funcrel`、`aligned`、`indirect` 与未定义位不在支持域
//!   （[`Error::UnsupportedEncoding`]）。二分表项必须是定长编码。
//! - 记录格式：32 位 DWARF（`length` u32），64 位扩展长度不在支持域
//!   （[`Error::BadLength`]）；CIE 版本 1、3、4；augmentation 认「空」与
//!   `z` 起头的 `R`、`L`、`P`、`S` 四字母。
//! - 指令子集：`nop`、`advance_loc` 族、`def_cfa` 族、`offset`、
//!   `restore`（含 `restore_extended`）、`undefined`、`same_value`、
//!   `remember_state`/`restore_state`；其余（`set_loc`、两类表达式、
//!   `register`）按 [`Error::UnknownInstruction`] 拒。
//!
//! ## 展开语义
//!
//! - 栈顶帧按 `pc` 本身查行（不是 `pc - 1`）：进程停在哪一行就是哪一行；
//!   其后各帧的程序计数器是返回地址，按 `pc - 1` 查行（落在调用指令上）。
//! - 叶子函数：栈顶帧落在没有 `FDE` 的代码上、或该行的返回地址规则是
//!   `undefined` 时，返回地址仍在返回地址寄存器里、栈指针不动——只对有
//!   返回地址寄存器的架构、只对栈顶帧做这一步推断；非栈顶帧遇 `undefined`
//!   即链尾。
//! - CFA 即调用者帧的栈指针；各寄存器在调用者帧里的取值按行规则求
//!   （`offset` 读内存，`same_value` 沿用，`undefined` 无值）。返回地址
//!   为 0 即链尾；一帧推不动（程序计数器与栈指针都不变）按
//!   [`Error::NoProgress`] 拒，不空转。
//!
//! ## 不执法面
//!
//! - `offset` 的 factored offset 为 0 时按规范字面落成 `Offset(0)`
//!   （libunwind 把它当未保存，是实现侧特例，本 crate 不替格式加这条）。
//! - 号数达到 [`NREGS`] 的寄存器规则不跟踪——展开链不读它们。
//! - 表项与 `FDE` 的 PC 区间是否逐项相符归宿主自检面（契约二.1 第二刀）。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod cfa;
mod frame;
mod hdr;
mod read;
mod walk;

use core::fmt;

pub use cfa::{Cfa, NREGS, Rule, Row, STATE_DEPTH};
pub use frame::{Cie, EhFrame, Fde};
pub use hdr::EhFrameHdr;
pub use walk::{Arch, Context, Frame, Walker, AARCH64, X86_64};

/// `DW_EH_PE_*` 指针编码（LSB「Pointer Encoding」）：低 4 位是格式，
/// 0x10 到 0x40 是应用部，0x80 是 `indirect`。
pub mod pe {
    /// 指针宽无符号值。
    pub const ABSPTR: u8 = 0x00;
    /// 无符号 LEB128。
    pub const ULEB128: u8 = 0x01;
    /// 2 字节无符号。
    pub const UDATA2: u8 = 0x02;
    /// 4 字节无符号。
    pub const UDATA4: u8 = 0x03;
    /// 8 字节无符号。
    pub const UDATA8: u8 = 0x04;
    /// 有符号 LEB128。
    pub const SLEB128: u8 = 0x09;
    /// 2 字节有符号。
    pub const SDATA2: u8 = 0x0a;
    /// 4 字节有符号。
    pub const SDATA4: u8 = 0x0b;
    /// 8 字节有符号。
    pub const SDATA8: u8 = 0x0c;
    /// 值相对字段自身地址。
    pub const PCREL: u8 = 0x10;
    /// 值相对代码段节地址（不在支持域，仅供调用方比对）。
    pub const TEXTREL: u8 = 0x20;
    /// 值相对所在节的节地址。
    pub const DATAREL: u8 = 0x30;
    /// 值相对函数起点（不在支持域，仅供调用方比对）。
    pub const FUNCREL: u8 = 0x40;
    /// 按指针宽度对齐（不在支持域，仅供调用方比对）。
    pub const ALIGNED: u8 = 0x50;
    /// 值是「指向指针的指针」（不在支持域，仅供调用方比对）。
    pub const INDIRECT: u8 = 0x80;
    /// 字段缺席。
    pub const OMIT: u8 = 0xff;
}

/// 解析与展开错误（域外输入一律显式拒，不 panic）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 字段中途到尾：记录、节或表在字段读完之前结束。
    Truncated,
    /// 记录长度不合：越过节尾、装不下标识字段、64 位扩展长度不在支持域。
    BadLength,
    /// 版本、标识、表项或数值不合：版本域外、CIE 标识非零、二分表无序、
    /// CIE 指针落不到 CIE、LEB128 或步长溢出、CFA 未定义即被引用。
    BadFormat,
    /// 指针编码字节不在支持域。
    UnsupportedEncoding(u8),
    /// `DW_CFA_` 指令不在支持子集内。
    UnknownInstruction(u8),
    /// `remember_state` 超过 [`STATE_DEPTH`]。
    StateOverflow,
    /// 行推不动：该处 CFA 未定义、CFA 寄存器无值或地址运算溢出。
    BadFrame,
    /// 读目标内存失败。
    ReadFault(u64),
    /// 推进一帧后程序计数器与栈指针都不变（防空转）。
    NoProgress,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Error::Truncated => "记录或表在字段中途结束",
            Error::BadLength => "记录长度不合",
            Error::BadFormat => "格式不合",
            Error::UnsupportedEncoding(e) => return write!(f, "指针编码不在支持域：{e:#04x}"),
            Error::UnknownInstruction(op) => return write!(f, "DW_CFA 指令不在支持子集：{op:#04x}"),
            Error::StateOverflow => return write!(f, "remember_state 超过 {}", STATE_DEPTH),
            Error::BadFrame => "行推不动",
            Error::ReadFault(a) => return write!(f, "读目标内存失败：{a:#x}"),
            Error::NoProgress => "推进一帧后程序计数器与栈指针都不变",
        };
        f.write_str(s)
    }
}

impl core::error::Error for Error {}
