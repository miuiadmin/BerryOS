//! berry-rspproto —— GDB 远程串行协议（RSP）的编解码纯函数 crate（devtools 总体设计
//! 契约一条款 2：`.agents/plans/devtools/design.md`「内核级早期联调桩 `kgdb-stub`」——内置
//! 零分配的 GDB RSP 状态机，真机早期 Bringup 阶段直接挂 `aarch64-none-elf-gdb`）。客机
//! `debugserver` 与内核 `kgdb-stub` 共用这一份协议单源。语法以 GDB 用户手册「Remote
//! Protocol」一章为准（<https://sourceware.org/gdb/current/onlinedocs/gdb.html#Remote-Protocol>），
//! 这里引的是 Overview、Standard Replies、Stop Reply Packets、Packets、General Query Packets
//! 五节；号位以 Target Descriptions 下的 AArch64 Features 一节为准。`probe` 模块在抽象
//! 字节传输上驱动真实会话，并把停止现场交给 `berry-trapface::debug::DebugStopRecord`。
//!
//! 家族形态照 berry-aiproto（纯函数、零 unsafe、零依赖、零 IO）；本 crate 连 `alloc`
//! 也不开——内核上下文里没有堆。`cfg_attr(not(test), no_std)`：库本体 no_std
//! （workspace none-target 全量构建可编），test 构建放开 std 仅为测试挂具。host 测试经
//! justfile test-host 显式行跑。三个模块：[`frame`] 是帧层，[`packet`] 是请求包、拒包
//! 应答与停止应答，[`aarch64`] 与 [`x86_64`] 是寄存器号位。
//!
//! ## 帧与字节流（Overview 一节的要点）
//!
//! - 一个包是一帧：`$`、包数据、`#`、两位十六进制校验和。校验和是包数据各字节
//!   之和取低八位，按**未转义**的数据算。
//! - 转义：包数据里的 `}`、`#`、`$`、`*` 四个字符，发送前在前面放一个 `}`，并把该
//!   字节与 `0x20` 异或；接收时 `}` 之后的字节与 `0x20` 异或。
//! - 应答：收包的一方校验无误回 `+`，有误回 `-`；发包的一方等到 `+` 才算送达。
//! - 帧以外、两个包之间出现的其他字节不是协议内容，丢弃。
//!
//! ## 包数据里的约定（Overview 一节的要点）
//!
//! - 包数据里不出现 `#` 与 `$`（二进制的 `X` 包除外，本 crate 不收它）；字段用 `,`、`;`、`:` 分隔。
//! - 数都是十六进制，不写前导零；信号号与错误号固定两位（所以 GDB 信号表里的 11 写进包是 `0b`）。
//! - 二进制数据写成每字节两位十六进制——[`packet::Hex`] 读、[`packet::put_hex`] 写。
//!
//! ## 三种标准应答（Standard Replies 一节）
//!
//! - 空应答（`$#00`）：这条命令桩不支持。
//! - `OK`：成功。
//! - `E NN`：出错，`NN` 是两位十六进制；协议几乎不规定错误号的含义。
//!
//! ## 本 crate 收的请求包（Packets 一节）
//!
//! - `?`：问目标为什么停下，答复是停止应答。
//! - `g`、`G XX…`：读、写全部寄存器。寄存器块里每个寄存器按目标字节序，次序与大小由目标
//!   描述定（见 [`aarch64`]）；`g` 的应答里可以用一串 `x` 表示某个寄存器的值取不到。
//! - `m addr,length`、`M addr,length:XX…`：读、写内存。`M` 只写进去一部分时回错误。
//! - `c [addr]`、`s [addr]`：继续、单步，可带恢复地址。
//! - `D`、`D;pid`：分离；带进程号时只分离那个进程。
//! - `qSupported [:特性…]`：互通有无。特性写成 `名字+`、`名字-` 或 `名字=值`。
//! - `qXfer:features:read:target.xml:offset,length`：读取目标描述（默认 AArch64，亦支持 AMD64）。
//! - `Z 类型,addr,kind`、`z 类型,addr,kind`：插入、删去断点与观察点。类型 `0` 是软件断点、
//!   `1` 是硬件执行断点、`2` 是写观察点、`3` 是读观察点、`4` 是读写观察点；`kind` 是十六
//!   进制，观察点是盯的字节数，断点由目标解释（没有架构专用的取值就是 `0`）。类型不认识
//!   回空串；一对 `Z`/`z` 要么都支持要么都不支持，操作要幂等。
//! - `c[addr];thread:T;generation:G` / `s[addr];thread:T;generation:G` 是 BerryOS 会话扩展；
//!   线程与停止代数在执行前核对，普通 `c`/`s` 使用当前停止上下文。
//!
//! ## 停止应答（Stop Reply Packets 一节）
//!
//! - `S AA`：收到信号 `AA`。
//! - `T AA n:r;n:r;…`：同上，外加若干对。`thread:r` 是停下来的线程；`n` 是十六进制的寄存器
//!   号时，`r` 是目标字节序的寄存器值；`core:r` 是核号；认得的停止原因至多一个，有的话
//!   `AA` 应是陷阱信号 `05`。
//! - 停止原因：`swbreak:`、`hwbreak:` 的值留空，默认不发，GDB 在 `qSupported` 里声明认了才发；
//!   `watch:`、`rwatch:`、`awatch:` 的值是数据地址，分别是写、读、读写观察点命中。
//! - 线程号是十六进制；多进程扩展开着时写成 `p 进程号.线程号`。
//! - 信号号的含义由 GDB 源码的 `gdb/signals.h` 定，写进包里是两位十六进制。手册正文给了陷阱信号
//!   `05`；页故障是 GDB 信号表里的 11，包里写 `0b`（GDB 信号表取传统 Unix 的次序，与 Linux 的
//!   SIGSEGV 相同）——这个数没有在源码原文核到，改它只动 [`packet::SIGSEGV`] 一处。
//!
//! ## AArch64 号位（AArch64 Features 一节）
//!
//! - 目标描述特性 `org.gnu.gdb.aarch64.core`：`x0` 到 `x30`（64 位）、`sp`、`pc`（64 位）、
//!   `cpsr`（32 位），依次是 0 到 33。可选的 `org.gnu.gdb.aarch64.fpu`：`v0` 到 `v31`
//!   （128 位）、`fpsr`、`fpcr`，依次是 34 到 67。本 crate 只立核心的三十四个（[`aarch64`]）。
//!
//! ## 本 crate 定的口径（协议原文留白处）
//!
//! - 一个包去掉帧与转义之后的数据上限是 [`frame::CAP`]（1024 字节）。超帽的包整包
//!   拒收，余下的输入一直丢到下一个 `$`。
//! - 包尾之前又出现一个 `$`，前一个包算没发完就被放弃，拒收，从新的 `$` 重新起包。
//! - 校验和的两位十六进制不分大小写；不是十六进制就拒收。
//! - 包名认识而内容不合规算畸形，回 [`packet::MALFORMED`]（`E01`）。长度为零的读写、字节数
//!   不等于长度的 `M`、带条件列表的 `Z0`/`Z1` 都算畸形。
//! - 停止应答总是带 `thread:`。读停止应答时，`thread:` 出现两次、认得的停止原因多过一个，
//!   都算不合规；线程号 `-1`（全部线程）与 `0`（任意线程）这里不建模，读到算不合规。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod aarch64;
pub mod frame;
pub mod packet;
pub mod probe;
pub mod x86_64;
