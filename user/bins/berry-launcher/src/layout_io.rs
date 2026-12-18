//! layout_io —— 布局读写面（GUI-8 段③ W1，docs/GUI-8实施设计草案-v1.0.md
//! §4 段③「布局读写」+ §3-裁决四-b fs 让位序；波3-件⑦ 起文件 I/O
//! 半程走 appshell::conf——本模块只留 LAYOUT.JSN schema 与桌面语义）。
//!
//! 责任：FAT12 卷根 `LAYOUT.JSN` 读 → berry-layout parse → Owned 镜像
//! （镜像、默认装填、冒烟变体与 canonical 编码这些纯面 2026-12-08 起住
//! berry-appshell 的 `launchlayout`，这里经再导出原名可用）。
//! 三约束（草案 §4 段③）：**缺席回落默认** + **读/解析失败回默认重写
//! 自愈** + **写失败非致命**（eprintln 诊断后照用内存布局，launcher 不
//! 死——常驻纪律）。
//!
//! **冻结相零扰动**（草案 R1 修约 1/2）：launcher extras 恰 [wm] →
//! `fs_h()==0`（main 传 `fs_ready=false`）→ 默认布局直返零 RPC（libc
//! 文件面无 fs gift 本就降级 ENOENT——显式早退 = 零 fd 表触面零噪音，
//! 语义等价而面更窄）。
//!
//! 写路径纪律：单簇 ≤2048B 近原子（`LAYOUT_BYTES_MAX` 单源—— berry-
//! layout 双侧执法）；严格串行单 RPC 会话（fsclient 单读者协议——一
//! 请求一应答无请求序号，本模块一次只持一个 fd，open→…→close 不交
//! 叠）；**close 即 commit**（TRUNC(游标)——C-1 裁决 2 两段式，bsh
//! `put_file` 同款）——I/O 半程在 appshell::conf 同款保真。
//!
//! Owned 镜像动机：`parse` 产物 `Layout<'a>` 钉在输入缓冲（零拷贝切
//! 进），读入缓冲是 `load()` 局部——镜像拷出（app id ≤24B/格）让布局
//! 值跟调用方走，免 static mut 缓冲 + 生命周期穿透。
//!
//! **段④ 冒烟往返（本模块唯一标记面）**：数据盘根 `GUI8.SMK` 的**全部
//! 字节** == [`SMOKE_MAGIC`] 时才进冒烟支路——`LAYOUT.JSN` 已存在且 ==
//! 确定性变体 → 打 `LAYOUT ok n=<cells>`（跨 boot 读回证明，恰一次）；
//! 否则写变体 + 读回自检，过链才打 `LAYOUTW ok`（写后 close=commit 已
//! 落）。哨兵缺席/载荷不符（常态 boot）= 上述零打印零额外语义；冻结相
//! 更被 `fs_ready=false` 结构性短路（哨兵探测本身也是 RPC，故必须排在
//! 此门之后）。**哨兵只读一次**：main 调 [`smoke_mode`] 取 bool，再传入
//! [`load`] 与 frameloop——本模块不再二次 open（避免读写窗内哨兵被换）。
//!
//! 变体形态（确定性，见 [`smoke_variant`]）：注册表首 app 钉 (page 0,
//! row 0, col 0)——冒烟点击靶；其余格移 page 3 并保 row/col（冲突时
//! 自 page 3 倒序 row-major 找空位）。APPDEMO+APPQUIET 下 canonical
//! emit = `{"schema":1,"cells":[{"app":"APPDEMO","page":0,"row":0,
//! "col":0},{"app":"APPQUIET","page":3,"row":0,"col":1}]}`。

use berry_appshell as appshell;
use berry_layout::{parse, LAYOUT_BYTES_MAX};

use appshell::conf::{read_key, write_key, ConfKey, ReadOutcome};
use berry_svcctl::parse_bui_clock_override;

pub use appshell::launchlayout::{
    default_layout, encode_owned, owned_from, same_cells, smoke_payload_matches, smoke_variant,
    OwnedLayout, SMOKE_MAGIC,
};
use crate::icons::AppEntry;

/// 卷根布局文件（8.3 大写名单——fsmgr 单 FAT 卷根；CWD 默认根，bsh
/// 相对路径同形）。单簇帽 = `LAYOUT_BYTES_MAX`（2048——berry-layout
/// 双侧执法单源）。
const LAYOUT_KEY: ConfKey = ConfKey { path: b"LAYOUT.JSN\0", cap: LAYOUT_BYTES_MAX };
const BUI_KEY: ConfKey = ConfKey { path: b"BUI.HOT\0", cap: 4096 };
const BUI_HOT2_KEY: ConfKey = ConfKey { path: b"BUI.HOT2\0", cap: 4096 };

/// 装载期 BUI 首片：只接受单个纯文本节点作为状态栏时钟覆盖。
/// 这是装载换代，不是运行期热替换；任何坏帧都保留旧默认文本。
pub fn load_bui_clock() -> Option<([u8; appshell::scene::STATUS_CLOCK_MAX], usize)> {
    let ReadOutcome::Bytes(blob) = read_key(&BUI_KEY) else { return None };
    parse_bui_clock(&blob)
}

/// 运行期 BUI 帧的**boot 期预读 stash**：fs 读只发生在装载相位（gui_guard
/// 禁运行环 fs 入口——帧环一次 fs 请求会按帽卡住桌面）。坏帧在装载期就
/// 分型入 stash，运行环零 fs 零阻塞。
pub enum BuiHot2Stash {
    Absent,
    Bad,
    Ok(([u8; appshell::scene::STATUS_CLOCK_MAX], usize)),
}

static mut BUI_HOT2_STASH: BuiHot2Stash = BuiHot2Stash::Absent;

/// 装载相位调用（main 布局装载点旁）；一次性读 + 解析 + 入仓。
pub fn stash_bui_hot2() {
    let stash = match read_key(&BUI_HOT2_KEY) {
        ReadOutcome::Bytes(blob) => match parse_bui_clock(&blob) {
            Some(v) => BuiHot2Stash::Ok(v),
            None => BuiHot2Stash::Bad,
        },
        _ => BuiHot2Stash::Absent,
    };
    unsafe { BUI_HOT2_STASH = stash };
}

/// 运行环取帧：只读 stash，零 fs（on_key 哨兵触发应用）。
pub fn take_bui_hot2_runtime() -> Option<([u8; appshell::scene::STATUS_CLOCK_MAX], usize)> {
    unsafe {
        if let BuiHot2Stash::Ok(v) = BUI_HOT2_STASH {
            return Some(v);
        }
    }
    None
}

/// 运行环坏帧分型（Absent 静默——与 #237 缺席纪律一致）。
pub fn bui_hot2_is_bad() -> bool {
    unsafe { matches!(BUI_HOT2_STASH, BuiHot2Stash::Bad) }
}

fn parse_bui_clock(blob: &[u8]) -> Option<([u8; appshell::scene::STATUS_CLOCK_MAX], usize)> {
    let val = berry_svcctl::parse_bui_clock_override(blob, appshell::scene::STATUS_CLOCK_MAX)?;
    let mut text = [0u8; appshell::scene::STATUS_CLOCK_MAX];
    text[..val.len()].copy_from_slice(val);
    Some((text, val.len()))
}

/// 冒烟相哨兵文件（8.3 大写；smoke-image 交互相数据盘根造此件）。**授权
/// 面 = 内容不是文件名**：仅当载荷逐字节 == [`SMOKE_MAGIC`] 才进 [`load`]
/// 的冒烟往返支路；常态 boot 绝无此载荷。帽 = 魔数长（超长文件归
/// Oversize → 非冒烟——与旧「多读 1 字节」判别等价）。
const SMOKE_KEY: ConfKey = ConfKey { path: b"GUI8.SMK\0", cap: SMOKE_MAGIC.len() };

/// 读-判-自愈三约束收口（main 单次调用）。`fs_ready` = main 单次取值的
/// fs gift 就绪性（`fs_h()!=0`；false = 冻结相直返默认——零 RPC 零 fd
/// 面，W1 冻结十段零字节扰动的结构性保证）。`smoke` = main 经
/// [`smoke_mode`] 单次读取的哨兵判定（真 = 冒烟往返支路，段④ 标记面；
/// 假 = 原三约束面逐字节不变）。
pub fn load(reg: &[AppEntry], smoke: bool, fs_ready: bool) -> OwnedLayout {
    if !fs_ready {
        return default_layout(reg);
    }
    if smoke {
        return smoke_load(reg);
    }
    match read_key(&LAYOUT_KEY) {
        ReadOutcome::Absent => heal(reg, None),
        ReadOutcome::Oversize(n) => heal(reg, Some(format!("too big {n}"))),
        ReadOutcome::Failed(e) => heal(reg, Some(format!("read errno={e}"))),
        ReadOutcome::Bytes(b) => match parse(&b) {
            Ok(l) => owned_from(&l),
            Err(e) => heal(reg, Some(format!("parse {} at {}", e.desc(), e.at()))),
        },
    }
}

/// 冒烟模式探测（main 单次调用；结果同时门控 layout 冒烟往返与
/// frameloop 的 `CLICK ok` / `launcher: click ready`）。**fail closed**：
/// `fs_ready=false` 冻结相直返 false（零 RPC）；文件缺席、I/O 失败、
/// 短读/长读、任一异字节一律 false——只认 [`SMOKE_MAGIC`] 全字节精确
/// 匹配。
pub fn smoke_mode(fs_ready: bool) -> bool {
    if !fs_ready {
        return false;
    }
    match read_key(&SMOKE_KEY) {
        ReadOutcome::Bytes(b) => smoke_payload_matches(&b),
        _ => false,
    }
}

/// 冒烟往返支路（`GUI8.SMK` 载荷精确匹配）：
///
/// - 卷根 `LAYOUT.JSN` 已在册且与 [`smoke_variant`] 全等（无视书写序，
///   按四元组多重集比对）→ 打 `LAYOUT ok n=<cells>` 后直接用（跨 boot
///   读回证明；本 boot 零写）。
/// - 缺席/异常/不等 → 写确定性变体；`persist` 过链（含 close=commit）
///   后再全量读回比对，仍全等才打 `LAYOUTW ok`。写失败非致命（沿用
///   `save` 的 eprintln 收口，launcher 照用内存变体）。
///
/// 诊断一律小写 `layout` 前缀——绝不产 `LAYOUT ok` / `LAYOUTW ok` 子串
///（标记 canon：grep -qF 存在性断言）。
fn smoke_load(reg: &[AppEntry]) -> OwnedLayout {
    // GUI-8 冒烟验收是双 app 基准（APPDEMO 点击 + APPQUIET 跨页）；
    // 桌面常态注册表现在有 9 app，冒烟支路仍取前两格钉板——canonical
    // 109B / host 对拍 /点击靶全部零漂。
    let n = reg.len().min(2);
    let want = smoke_variant(&reg[..n]);
    if want.cells().is_empty() {
        return want; // 空注册表：无可持久化内容（persist 同 save 静默跳过）
    }
    match read_key(&LAYOUT_KEY) {
        ReadOutcome::Bytes(b) => match parse(&b) {
            Ok(l) => {
                let got = owned_from(&l);
                if same_cells(&got, &want) {
                    println!("LAYOUT ok n={}", got.cells().len());
                    return got;
                }
                elog!("launcher: layout smoke variant differs -- rewrite");
            }
            Err(e) => elog!("launcher: layout smoke parse {} at {}", e.desc(), e.at()),
        },
        ReadOutcome::Absent => {}
        ReadOutcome::Oversize(n) => elog!("launcher: layout smoke too big {n} -- rewrite"),
        ReadOutcome::Failed(e) => elog!("launcher: layout smoke read errno={e} -- rewrite"),
    }
    if let Err(e) = persist(&want) {
        elog!("launcher: layout {e}");
        return want;
    }
    // 读回自检（同 boot 二次读——fs 面写后读一致；不一致 = 落盘面破缺，
    // 不打标记，smoke 侧由标记缺失 loud）。
    match read_key(&LAYOUT_KEY) {
        ReadOutcome::Bytes(b) => match parse(&b) {
            Ok(l) if same_cells(&owned_from(&l), &want) => println!("LAYOUTW ok"),
            Ok(_) => elog!("launcher: layout smoke readback differs"),
            Err(e) => elog!("launcher: layout smoke readback parse {}", e.desc()),
        },
        ReadOutcome::Absent => elog!("launcher: layout smoke readback absent"),
        ReadOutcome::Oversize(n) => elog!("launcher: layout smoke readback too big {n}"),
        ReadOutcome::Failed(e) => elog!("launcher: layout smoke readback errno={e}"),
    }
    want
}

/// 回默认 + 重写自愈（`why` = 诊断前缀，None = 缺席常态零打印——首
/// boot 无文件非异常；写失败在 `save` 内非致命收口）。
fn heal(reg: &[AppEntry], why: Option<String>) -> OwnedLayout {
    if let Some(w) = why {
        elog!("launcher: layout {w} -- default");
    }
    let d = default_layout(reg);
    save(&d);
    d
}

/// 全量写自愈（bsh `put_file` 形态）：Owned → Layout 重建 → emit
/// canonical ≤2048 → appshell::conf 单簇原子写（close=commit——O_TRUNC
/// 省略 = 覆写幂等，旧长于新时残留被 TRUNC 截断，bsh 同款语义注记）。
/// 一切失败非致命——eprintln 后返。
fn save(owned: &OwnedLayout) {
    if owned.is_empty() {
        return; // 0 cell：emit 拒 EmptyCells——无可持久化内容
    }
    if let Err(e) = persist(owned) {
        elog!("launcher: layout {e}");
    }
}

/// 写盘收口（`save` 与冒烟往返共用）：Ok = write 全量 + close(commit)
/// 过链。Err = 诊断串（调用方决定非致命收口；串面与历史 eprintln 逐
/// 字节同形）。
fn persist(owned: &OwnedLayout) -> Result<(), String> {
    if owned.is_empty() {
        return Ok(()); // 0 cell：无可持久化内容（同 save 静默语义）
    }
    let (n, out) = encode_owned(owned)?;
    write_key(&LAYOUT_KEY, &out[..n]).map_err(|e| format!("write errno={e}"))
}

// ---- host/交叉编译测试面（纯逻辑：变体装配 + 四元组全等 + canonical
// ---- 编码；RPC 面经 appshell::conf→Host 绑定表——测试进程未绑定即
// ---- 默认缺席面，本组用例只碰纯函数）----
//
// 可执行性注记：本 crate 唯一可编译目标是 aarch64-unknown-linux-musl
//（berry-libc 全定义 libc shim，含 AArch64 ELF 专用 inline asm/crt0）。
// 宿主机（aarch64-apple-darwin）构建在 berry-libc 的 `adrp
// BERRY_ARGV` 处硬失败，故 `cargo test` 宿主路结构性不可达；本仓
// `just test-host` 亦不收 launcher（独立 escape 小工作区，不入
// user/Cargo.toml members）。测试构建经
// `cargo test --no-run --target aarch64-unknown-linux-musl` 编译过链，
// 执行需 qemu-user（本机未装）。下列用例只碰纯函数，零 RPC/零 fd。
