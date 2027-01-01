//! 输出/stdio —— fd 0/1/2 → console channel（真实现档）
//!
//! fd 模型（C-1 刀 2 起）：0/1/2 = console/stdin 原路径**一字不动**（R6）；
//! fd≥3 = fs-backed（`fs.rs`——fd 表游标 + close 即 commit，C-1 两裁决）。
//! 1/2 = console 发端别名（写方向）、0 = env 块 stdin 端（d-3b 起真输入
//! ——channel recv，零长消息 = EOF 约定），都经**env 块**交付（d-3a，见
//! `berry_libc_boot`）；fd≥3 的 read/write/close/lseek 分流 `fs.rs`（不在
//! 册 fd 的 EBADF 面由那边统一收口）。
//!
//! 发送契约（雷 2 教训 + A-2 修订）：**阻塞重发**——`-EBUSY`（console 队列
//! 满）→ `clock_read` + `wait_one(console, WRITABLE, 10s)` 睡等重试（超时
//! 重臂）。纯自旋曾是 G-eco-d 的短命验收程序可容忍形态（自旋窗有界），
//! A-2 起常驻 std 服务（bsh）上线——自旋者永不出 runqueue，RR 环序冻结、
//! 排水窗口被占优者垄断 = 长跑饱和下结构性饿死（雷 2，`user.rs` 八站点
//! 同款修法）；阻塞者经 recv 侧 `wake_matching` 公平分槽。分片 ≤192B
//! （channel inline 帽 256）。
//!
//! **非 BUSY 即弃（F182，2026-11-24）**：`channel_send` 返 `-EBADSTATE`（对端
//! DEAD——391ba2c6 令牌永生刀起）、`-EFAULT`（调用方
//! 缓冲不可访问）、`-EBADF`（句柄无效，含 env 块破缺的 console=0）等一律放弃
//! 本次写并回报 errno（EPIPE / EFAULT / EIO）——重试在这些错误上无出路，形态
//! 是热自旋（写者从睡等退化为永久占满时间片，直到重启）。EPIPE 另按 POSIX 发
//! SIGPIPE：默认动作终止（141）；SIG_IGN 或 handler（Rust std 启动即 SIG_IGN）
//! 则写者得 -1/EPIPE。对端 DEAD 由内核 `sys_channel_send` 先于满检判读：
//! 读端退出且其句柄表排空之后，写者至多睡等一个 10s 帽即得 EPIPE；读端
//! 句柄尚未排空的那一窗里队满仍走上面的 EBUSY 睡等。

use core::ptr;

use berry_fsclient::AliasTable;
use berry_sys::{berry_channel_recv, berry_channel_send, berry_clock_read,
                berry_object_wait_one, BERRY_ERR_BAD_STATE, BERRY_ERR_BUSY, BERRY_ERR_FAULT,
                CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, Status};

use crate::{c_char, c_int, c_long, c_void, size_t, ssize_t, FILE};

static mut CONSOLE_H: u32 = 0;
static mut STDIN_H: u32 = 0; // d-3b 预留（env 块 handles[1]；read 面随后开）
// A-2/P6：env 块 extras 四槽（gift[4..] 位）——extras[0] = rootfs VMO
// READ dup（bsh）或 P6 A-1 第三/四位（fsmgr 得服务端端 `gift2_h()`、bsh
// 得 fs 客户端端 `fs_h()`——同槽两位经 spawn 侧的 gift 排布区分，见
// berry-exec 注）；A2-3 第三位 = netd 服务端端 NET_A dup（socket ABI 与
// bsh EVS 自验——登记入口取 `netd_cli_h()`，裸共享端 `netd_h()`）；GUI-4
// 段② 第四位 = input 客户端端（bsh `inputpoll`——
// `input_h()`）；GUI-2 段③ 起 extras 首/次位再挂 gfxdemo 的 present/hdi
// 客户端端（`present_h()`/`hdi_h()`）、第三/四位再挂 guifbd 的 present/
// hdi 服务端端（`present_srv_h()`/`hdi_srv_h()`）；GUI-5 起首位再产两枚
// ——gfxdemo 的 wm 域客户端端（`wm_cli_h()`——端点换手：present/hdi 客
// 户端端改随 gui-wmd，`present_h()` 保留旧注）与 gui-wmd 的 wm 服务端
// 端（`wm_srv_h()`）、次位再产 inputd 的 wmd 推送客户端端
// （`wm_push_h()`）与 gui-wmd 的推送服务端端（`wm_push_srv_h()`）、
// 第三/四位再产 gui-wmd 的 present/hdi 客户端端（`wm_present_h()`/
// `wm_hdi_h()`——guifbd 客户端端换手件）——同槽多产面惯例
// （gift2/gift3 同款）；GUI-8 段② 起第三位再产 berry-launcher 的 app
// 域客户端端（`app_cli_h()`——app 域 serve 对的客户端端，dormant 至
// 段③ 消费）。
// T-1 自描述对占固定位 gift[2]/[3]（前缀紧致律——自描述对前移、extras
// 后挪，产侧 extra<2 不再中段留 0 洞）：GIFT_H[2] = self_proc MANAGE|
// DUPLICATE dup（`self_proc_h()`——pthread_create 的 thread_create 面）、
// GIFT_H[3] = self_vmar MAP|MANAGE|DUPLICATE dup（`self_vmar_h()`——
// 子线程栈映射/回收面）。
static mut GIFT_H: [u32; 6] = [0; 6];
static mut STACK_TOP: usize = 0;

// —— argv 面（d-3a env 块）：静态落位（名区 256B + 16 槽 + NULL 终结）——
static mut ARGV_STR: [u8; 256] = [0; 256];
static mut ARGV_PTR: [*const c_char; 17] = [ptr::null(); 17];

// —— env 面（processargs v1.1 第二条消息）：静态落位（串区 256B + 16 槽 +
//    NULL 终结，ARGV 面同款手法）——ENV_STR 存 NUL 终结 KEY=VALUE 续段、
//    ENV_PTR 存项指针（environ 恒指向其基指针——boot 尾置位，空表 = 合法
//    NULL 终结数组）；ENV_LEN = 现项计数（stubs.rs 的 setenv/unsetenv
//    紧致重建面消费）。帽 256B/16 项如实文档化（无堆无增长，静态纪律；
//    整项或零项单调截断——产侧 berry-argv::env_blob 同律，扩容挂账 9）。
pub(crate) static mut ENV_STR: [u8; 256] = [0; 256];
pub(crate) static mut ENV_PTR: [*mut c_char; 17] = [ptr::null_mut(); 17];
pub(crate) static mut ENV_LEN: usize = 0;

// Both CRTs seed the stack bound and FILE pointers before entering std.
#[cfg_attr(target_arch = "x86_64", no_mangle)]
unsafe extern "C" fn berry_init_stdio(sp0: usize) {
    unsafe {
        STACK_TOP = sp0;
        stderr = ptr::addr_of_mut!(STDERR_FILE);
        stdout = ptr::addr_of_mut!(STDOUT_FILE);
    }
}

/// crt0 装配口：`_start` 汇编 `ldr x1, [BERRY_ARGV]` 取 argv 数组基址。
#[no_mangle]
pub static mut BERRY_ARGV: *const *const c_char = ptr::null();

/// crt0 落种口（`_start` 汇编直调）：x0 = **env 通道端**（bootstrap），
/// x1 = 初始栈顶（attr 谎报面数据源）。
///
/// env 块协议（BerryOS processargs v1.1，两条消息制——通道级 add-only：
/// 消息一 v1 恒形，消息二可选追加）：产侧在 `process_start` **前**把消息
/// 压进 env 端队列（确定性先行，无竞速）。消息一 payload = NUL 分隔
/// argv 字节串（首项 = 程序名）、随行 handles 按位语义：[0] = console
/// 发端别名（stdout/stderr）、[1] = stdin 端（d-3b）、[2]/[3] = T-1 自
/// 描述对、[4..] = extras——env 有无两态下逐字节恒形。消息二（env 消息，
/// 0 句柄）payload = KEY=VALUE\0 续装串（帽 256B、整项或零项单调截断），
/// 仅产侧导出集非空时发送——对自定入口（hello/berry-verify 永不二次
/// recv）结构性不可见，通道随子进程退出销毁。
///
/// 子侧两收：首收解析 argv 落 static 后返回 argc（argv 基址经
/// `BERRY_ARGV` 交汇编）；尾随第二收（同窗复用 blob/hs）探测 env 消息
/// ——非阻塞，返非 0（-EAGAIN = 产侧确定未发；其余错误码同桶防御）→
/// 空环境继续 boot（env 非生存面不杀进程；argv 破缺也不再是 loud 对静默
/// 的分档：libc 写返 -1 加 EIO——Rust std 程序的 `println!` 与
/// `write().unwrap()` 在首次打印即 panic，`panic = abort` 下退 134，只有
/// 自查写返回值的程序才跑完，可观察面只剩标记缺失——env 缺席仍是合
/// 法形）；返 0 → NUL 串逐项解析
/// （无 '=' 项跳过）落 `ENV_STR`/`ENV_PTR`（16 项帽＋NULL 终结、整项
/// 或零项截断同律），`environ` 恒置位＝`ENV_PTR` 基指针（空表 = 合法
/// NULL 终结数组——post-boot environ 永非 NULL 不变式）。
/// 协议破缺（首收失败/无 handle）→ argc=0 + console=0：后续任何打印 libc
/// 返 -1 加 EIO（F182 起不再自旋死）——Rust std 程序的 `println!` 在首次
/// 打印即 panic，`panic = abort` 下零输出退 134；只有自查写返回值的程序
/// 才静默跑完，标记缺失 = smoke FAIL 兜底。
#[no_mangle]
pub extern "C" fn berry_libc_boot(env: u32, sp0: usize) -> c_int {
    unsafe {
        berry_init_stdio(sp0);
        let mut blob = [0u8; 256];
        let mut nb = blob.len();
        // A-2：容量 2→3；P6 A-1：3→4；T-1：4→6；A2-3：6→7；GUI-4 段②：7→8。
        // 前缀紧致律布局
        // （与 berry-exec 产侧对偶）：[0]=console 发端别名、[1]=stdin 端、
        // [2]/[3]=T-1 自描述对（self_proc/self_vmar——spawn 侧条件装配，
        // 老调用面不送则位缺 0，`self_proc_h()==0` 即 pthread_create 的
        // EAGAIN 守门）、[4..]=extras（rootfs VMO READ dup 或 fsmgr 端 +
        // fs/blk 客户端端 + A2-3 netd 端 + GUI-4 段② input 端，按 spawn 侧
        // 排布区分，落 `GIFT_H` 四槽）。nh 取值域 = {1（无 stdin 老面）,
        // 4..=8（stdin → 自描述对必随行）}——nhandles 单调门控 presence，
        // 按实收落种向后兼容。
        let mut hs = [0u32; 8];
        let mut nh = hs.len();
        if berry_channel_recv(env, blob.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh) != 0 {
            return 0;
        }
        if nh >= 1 {
            CONSOLE_H = hs[0];
        }
        if nh >= 2 {
            STDIN_H = hs[1];
        }
        if nh >= 3 {
            GIFT_H[2] = hs[2];
        }
        if nh >= 4 {
            GIFT_H[3] = hs[3];
        }
        if nh >= 5 {
            GIFT_H[0] = hs[4];
        }
        if nh >= 6 {
            GIFT_H[1] = hs[5];
        }
        if nh >= 7 {
            GIFT_H[4] = hs[6];
        }
        if nh >= 8 {
            GIFT_H[5] = hs[7]; // GUI-4 段②：input 端（svcmgr 预拉分种）
        }
        // fs 私有应答通道刀：把自身 Process 句柄登记给 fs 客户端——写请求随行
        // 带它的一份副本，fsmgr 据此认写事务的主人死活（未交付 = 0，照登）。
        berry_fsclient::set_self_proc(GIFT_H[2]);
        // argv 解析：NUL 分隔字节串逐个拷进名区、记指针。
        let (mut argc, mut i, mut o) = (0usize, 0usize, 0usize);
        while i < nb && argc < 16 {
            let start = o;
            while i < nb && blob[i] != 0 {
                if o < ARGV_STR.len() {
                    ARGV_STR[o] = blob[i];
                    o += 1;
                }
                i += 1;
            }
            if i >= nb {
                break; // 尾串无 NUL：不完整，丢弃（svcmgr 侧恒补 NUL）
            }
            if o < ARGV_STR.len() {
                ARGV_STR[o] = 0;
                o += 1;
            }
            i += 1;
            ARGV_PTR[argc] = ARGV_STR.as_ptr().add(start);
            argc += 1;
        }
        ARGV_PTR[argc] = ptr::null();
        BERRY_ARGV = ARGV_PTR.as_ptr();
        // processargs v1.1 第二收（env 消息）：argv 解析落位后同窗复用
        // （blob/hs）探测——空队 -EAGAIN = 产侧确定未发（bsh run/管道/
        // run_capture 四产点已接真值、其余 spawn 点空导出集不发送；空队
        // recv 纯查询、内核队列状态与产侧发送序逐字节恒等零漂；environ
        // 指空 NULL 终结
        // 数组，std::env::vars_os 首项即停零行、getenv 扫零项恒 NULL，
        // uu env 无命令面输出与旧桩逐字节同）；其余错误码同桶防御降级空
        // 环境（env 非生存面不杀进程——argv 破缺同样不再有 loud 死法：
        // libc 写返 -1 加 EIO，Rust std 程序的 `println!` 首次打印即
        // panic、`panic = abort` 下退 134，只有自查写返回值的程序才跑完，
        // 可观察面只剩标记缺失；env 缺席是合法形，两者不再是 loud 对静默
        // 的分档）。
        nb = blob.len();
        nh = hs.len();
        if berry_channel_recv(env, blob.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh) == 0 {
            // NUL 串逐项解析：无 '=' 项跳过（'=' 语义校验不在编码层——
            // 产侧构造纪律 + 此处解析防御）；整项或零项单调截断——含
            // NUL 放不下即停、其后不再装（产侧 env_blob 同律）。
            let (mut ei, mut eo, mut ec) = (0usize, 0usize, 0usize);
            while ei < nb && ec < 16 {
                let start = ei;
                while ei < nb && blob[ei] != 0 {
                    ei += 1;
                }
                if ei >= nb {
                    break; // 尾串无 NUL：不完整，丢弃（产侧恒补 NUL）
                }
                let item = &blob[start..ei];
                ei += 1;
                if !item.contains(&b'=') {
                    continue; // 空项/无 '=' 项：跳过（编码面禁 \0\0 歧义——防御）
                }
                if eo + item.len() + 1 > ENV_STR.len() {
                    break; // 整项或零项：装不下即停，其后不再装
                }
                ENV_STR[eo..eo + item.len()].copy_from_slice(item);
                ENV_STR[eo + item.len()] = 0;
                ENV_PTR[ec] = ENV_STR.as_mut_ptr().add(eo);
                ec += 1;
                eo += item.len() + 1;
            }
            ENV_PTR[ec] = ptr::null_mut();
            ENV_LEN = ec;
        }
        // environ 恒置位（两分支同形）：空环境 = ENV_PTR[0] == NULL 的
        // 合法 NULL 终结数组——post-boot environ 永非 NULL 不变式（POSIX
        // 程序允许空表；旧 NULL 桩档退役）。
        crate::stubs::environ = ENV_PTR.as_mut_ptr();
        argc as c_int
    }
}

/// main 意外返回后的收口（crt0 跳入）。`bl main` 返回后 x0 仍持 main 返回码
/// （`bl` 不清 x0——零参桩读首参的合法面，见 lib.rs「ABI 口径」）；std 正路
/// 在 lang_start 内已 `libc::exit`，到这里的都是旁路，语义照走真退出。
#[no_mangle]
pub extern "C" fn berry_libc_park_after_main(code: c_int) -> ! {
    exit(code)
}

/// stdout 端零长 EOF（d-3c）：`park` 前一次性补发——d-3b「零长消息 = EOF」
/// 约定的**写侧**对称面。（hexyl 的 stdout 是 svcmgr 交接的私有通道端，
/// svcmgr 收到 EOF 才知输出终了（确定性验收，不赌超时）；对真 console 端
/// （stdhello 等）只是 0 字节消息，console 排水写 0 字节无扰。满队阻塞等
/// WRITABLE（`console_write` 同款，A-2 修订——自旋是雷 2 形态）；其余错误
/// 码放弃——协议破缺面没有更响的兜底，EOF 补发静默失败（对端 DEAD、句柄
/// 无效时重发恒错，原地重试是热自旋）。
///
/// 共享 stdout 端的进程不发（环境变量 [`STDOUT_EOF_MUTE_KEY`] 取值恰为
/// `1`）：bsh 以 `&` 起的后台作业拿的是壳自己的 stdout 端，那个端有三形。
/// 内核 console（串口控制台下的交互壳）：零长消息无人当 EOF 读，本就无扰。
/// 祖壳的采集对（前台子壳 `bsh 脚本` 的后台作业）：后台作业自退时的 EOF
/// 会被祖壳当成本命令输出的终了——其后子壳的输出全丢，子壳还得在回收前
/// 置等待帽内退完，否则被收杀。berry-term 的采集对（GUI 终端里的常驻
/// bsh）：帧循环把零长消息当子壳退出，后台作业一自退终端就误判 `bsh
/// exited`、杀掉重生。零长消息分不出写者，只能在写侧不发（bsh 清偿刀
/// F219）。两条契约边界：静默是 environ 属性、不看 stdout 是谁——继承了
/// 标记又给自己的子进程挂私有采集对的程序须自行 unsetenv，否则那个读者
/// 等不到 EOF；清环境（如 `env -i`）即解除静默。
pub fn send_stdout_eof() {
    let h = unsafe { CONSOLE_H };
    if h == 0 || stdout_eof_muted() {
        return;
    }
    let z = 0u8;
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(h, &z, 0, ptr::null(), 0);
        if s == 0 || s != BERRY_ERR_BUSY {
            return;
        }
        if deadline == 0 {
            let mut now = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                continue;
            }
            deadline = now + 10_000_000_000;
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs);
        deadline = 0;
    }
}

/// stdout 端 EOF 的静默标记：环境变量名（静态 NUL 结尾字节串）。取值恰为
/// `1` 时 [`send_stdout_eof`] 不发；缺席或其余值照发。bsh 给后台作业的环境
/// 带它（`user/bins/bsh/src/main.rs` 的 `exec_bg_items`）。
pub const STDOUT_EOF_MUTE_KEY: &[u8] = b"BERRY_NO_STDOUT_EOF\0";

/// 向后兼容旧版 stdout 端 EOF 静默环境变量名（静态 NUL 结尾字节串）。
pub const LEGACY_STDOUT_EOF_MUTE_KEY: &[u8] = b"BERRYOS_NO_STDOUT_EOF\0";

/// [`STDOUT_EOF_MUTE_KEY`] 或 [`LEGACY_STDOUT_EOF_MUTE_KEY`] 是否取值恰为 `1`。
fn stdout_eof_muted() -> bool {
    // SAFETY: 键是静态 NUL 结尾字节串；getenv 只读（ENV_PTR 线性扫，命中返
    // 值内指针，指向 NUL 结尾的静态区字节），每项末字节位置恒有 NUL 或整项
    // 边界，撕裂态下最远停在 ENV_STR 内。与另一线程的 setenv 重建并发属
    // POSIX 未定义的 getenv/setenv 并发类，同既有 getenv 调用面；本仓纪律
    // 面（unwrap、expect、切片、索引）零新增。
    unsafe {
        let is_one = |key: &[u8]| {
            let v = crate::stubs::getenv(key.as_ptr() as *const c_char);
            !v.is_null() && *v == b'1' && *v.add(1) == 0
        };
        is_one(STDOUT_EOF_MUTE_KEY) || is_one(LEGACY_STDOUT_EOF_MUTE_KEY)
    }
}

/// 系统字库的字节。拉起方（svcmgr 的 fontgift）在进程启动之前把一枚全系统共享的只读 VMO
/// 映射进了本进程——字库在前、系统符号包在后——并用两个环境变量 `BERRY_FONT_VA` 与
/// `BERRY_FONT_LEN` 告知字库那一段的范围。没有这两个变量（拉起方没给、或者不是图形进程）、
/// 值不成一个页对齐的非空范围，都返 `None`——调用方照点阵画文字。
pub fn system_font_bytes() -> Option<&'static [u8]> {
    mapped_env(b"BERRY_FONT_VA\0", b"BERRY_FONT_LEN\0", 4 << 20)
}

/// 系统共享只读资产包视图（`svcmgr::fontgift` `BRYAST01` 目录页 + 旧环境变量向后兼容）。
///
/// 物理页全系统一份、进程启动前只读映射；字段按需发现、缺项为 `None`。
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemAssets {
    /// 主无衬线矢量字库（`BerrySansSC-Regular.otf`）。
    pub sans: Option<&'static [u8]>,
    /// 系统等宽矢量字库（`NotoSansMono-Regular.ttf`）。
    pub mono: Option<&'static [u8]>,
    /// 可选衬线矢量字库。
    pub serif: Option<&'static [u8]>,
    /// 系统界面符号包（`BerrySymbols-Regular.bin`）。
    pub symbols: Option<&'static [u8]>,
}

/// 发现并读取系统共享资产包：优先解 `BERRY_ASSETS_VA` 指向的 `BRYAST01` 目录页，
/// 缺失项再用旧版 `BERRY_FONT_VA` / `BERRY_SYMBOLS_VA` 补齐（新应用配老 svcmgr 零回归）。
pub fn system_assets() -> SystemAssets {
    const PAGE: usize = 4096;
    const MAGIC: &[u8; 8] = b"BRYAST01";
    const ASSET_FONT_SANS: u32 = 1;
    const ASSET_FONT_MONO: u32 = 2;
    const ASSET_FONT_SERIF: u32 = 3;
    const ASSET_SYMBOLS: u32 = 5;
    const MAX_FONT: usize = 4 << 20;
    const MAX_SYMBOLS: usize = 256 << 10;

    let mut out = SystemAssets::default();
    if let Some(dir_va) = env_usize(b"BERRY_ASSETS_VA\0") {
        if dir_va != 0 && dir_va % PAGE == 0 {
            // SAFETY: 拉起方在进程启动前将 1 页只读资产目录映至 `dir_va`，进程终身有效。
            let hdr = unsafe { core::slice::from_raw_parts(dir_va as *const u8, 256) };
            if &hdr[0..8] == MAGIC {
                let ver = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
                let count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
                if ver == 1 && count <= 8 {
                    for i in 0..count {
                        let p = 16 + i * 24;
                        let kind = u32::from_le_bytes([hdr[p], hdr[p + 1], hdr[p + 2], hdr[p + 3]]);
                        let va = u64::from_le_bytes([
                            hdr[p + 8], hdr[p + 9], hdr[p + 10], hdr[p + 11],
                            hdr[p + 12], hdr[p + 13], hdr[p + 14], hdr[p + 15],
                        ]) as usize;
                        let len = u64::from_le_bytes([
                            hdr[p + 16], hdr[p + 17], hdr[p + 18], hdr[p + 19],
                            hdr[p + 20], hdr[p + 21], hdr[p + 22], hdr[p + 23],
                        ]) as usize;
                        let max = if kind == ASSET_SYMBOLS { MAX_SYMBOLS } else { MAX_FONT };
                        if va == 0 || va % PAGE != 0 || len == 0 || len > max {
                            continue;
                        }
                        // SAFETY: 条目指向同一枚只读资产 VMO 内的页对齐合法区间，进程终身有效。
                        let slice = unsafe { core::slice::from_raw_parts(va as *const u8, len) };
                        match kind {
                            ASSET_FONT_SANS => out.sans = Some(slice),
                            ASSET_FONT_MONO => out.mono = Some(slice),
                            ASSET_FONT_SERIF => out.serif = Some(slice),
                            ASSET_SYMBOLS => out.symbols = Some(slice),
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    if out.sans.is_none() {
        out.sans = system_font_bytes();
    }
    if out.symbols.is_none() {
        out.symbols = system_symbol_pack();
    }
    out
}

/// 系统等宽矢量字库的字节（来自共享只读资产目录 `ASSET_FONT_MONO`；不在位返 `None`）。
pub fn system_mono_font_bytes() -> Option<&'static [u8]> {
    system_assets().mono
}

/// 系统符号包的字节（全系统一份的界面符号，`tools/gensymbols.py` 的产物）。它接在字库
/// VMO 里字库的后面，范围由 `BERRY_SYMBOLS_VA` 与 `BERRY_SYMBOLS_LEN` 告知。没有这两个
/// 变量（系统盘里没有符号包、拉起方没给）、值不成一个页对齐的非空范围，都返 `None`——
/// 调用方照旧：约定图标号不画。
pub fn system_symbol_pack() -> Option<&'static [u8]> {
    mapped_env(b"BERRY_SYMBOLS_VA\0", b"BERRY_SYMBOLS_LEN\0", 256 << 10)
}

/// 环境变量给的一段只读映射（地址与长度各一个十进制变量）：页对齐、非空、不超过 `max` 才算数。
fn mapped_env(va_name: &[u8], len_name: &[u8], max: usize) -> Option<&'static [u8]> {
    const PAGE: usize = 4096;
    let va = env_usize(va_name)?;
    let len = env_usize(len_name)?;
    if va == 0 || va % PAGE != 0 || len == 0 || len > max {
        return None;
    }
    // SAFETY: 范围由拉起方在进程启动前映射并填好，进程终身有效；这里起只读。
    Some(unsafe { core::slice::from_raw_parts(va as *const u8, len) })
}

/// 环境变量取十进制正整数：没有、空、带非数字字符、溢出都返 `None`。
fn env_usize(name: &[u8]) -> Option<usize> {
    // SAFETY: `name` 以 NUL 结尾（调用点的字面量）；`getenv` 返回的串属 libc 的环境表，
    // 只读、以 NUL 结尾、进程终身有效。本库的 `c_char` 恒为 u8（宿主测试面上与
    // `core::ffi::c_char` 不是同一个类型）。
    let v = unsafe {
        let p = crate::stubs::getenv(name.as_ptr() as *const crate::c_char);
        if p.is_null() {
            return None;
        }
        core::ffi::CStr::from_ptr(p as *const core::ffi::c_char).to_bytes()
    };
    if v.is_empty() || v.len() > 20 {
        return None;
    }
    v.iter().try_fold(0usize, |acc, &d| {
        if d.is_ascii_digit() {
            acc.checked_mul(10)?.checked_add(usize::from(d - b'0'))
        } else {
            None
        }
    })
}

/// env 块 handles[1] 的 stdin 通道端（C-4b Ctrl-C 杀链消费：bsh 前台等待
/// 经 wait_many 并监 stdin READABLE，0x03 到达即 terminate(130)）；0 = 未
/// 交付（老 spawn 面），调用方退化为不监听 stdin。
pub fn stdin_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { STDIN_H }
}

/// env 块 handles[0] 的 console 发端别名（app-2：lifecycle 非阻塞诊断口
/// 消费——64-cap try-spin 面，与 [`console_write`] 的 EBUSY 阻塞重试形态
/// 分立〔草案 §2.2 诊断口纪律/§8.3 R3〕）；0 = env 块未解出（纯丢行）。
pub fn console_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { CONSOLE_H }
}

/// env 块 extras[0]（gift[4] 位）的 rootfs VMO handle（A-2：0 = 未交付——
/// svcmgr 系老程序；bsh 持 READ dup 经 berry-exec 流式取子程序 ELF）。
pub fn rootfs_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（P6 A-1：fsmgr 的 fs 服务端端——svcmgr 建
/// fs 对后经 env 块 extras 首位交付；0 = 未交付 = park 挂起）。与 [`rootfs_h`]
/// 同槽不同名：spawn 侧同一 gift 位对两种程序承载不同对象。
pub fn gift2_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（GUI-2 段③：gfxdemo 的
/// present 域 channel 客户端端——svcmgr 预拉 guifbd 段建对后客户端端随
/// gfxdemo 预拉 extras 首位直递（fresh 端非 dup，fs_b/net_b 先例），
/// gfxdemo 经它发 berry-guiproto present RPC；0 = 未交付 = guifbd 未起
/// （rootfs 相 arm 静默跳过 / bsh 手跑恒降级），调用方走 present absent
/// 退出行）。与 [`rootfs_h`]/[`gift2_h`] 同槽不同名：spawn 侧同一 gift
/// 位对不同程序承载不同对象（gift3 同款惯例）。GUI-5 起 gfxdemo 改连
/// wm 域经 gui-wmd 中继（[`wm_cli_h`] 同槽顶替——ADR #61 端点换手）；
/// 本访问器保留（旧 spawn 面兼容注记）。
pub fn present_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（GUI-5：gfxdemo 的 wm 域
/// channel 客户端端——svcmgr wmd arm 建对后客户端端随 gfxdemo 预拉
/// extras 首位直递（fresh 端非 dup，fs_b/net_b 先例），gfxdemo 的 wm 六
/// op + present/hdi 中继经它发（ADR #61 端点换手——present/hdi 客户端
/// 端改随 gui-wmd）；0 = 未交付 = wmd 未起（rootfs 相 arm 静默跳过 /
/// bsh 手跑恒降级），调用方走 wm absent 退出行）。GUI-8 前置 wiring 刀起
/// berry-launcher 同槽消费：svcmgr launcher arm 交付 wmd 客户端端 dup 柄
/// （门控 + 一次 WM_GETINFO + 单行 LAUNCH 非标记日志后 park 永驻）。与
/// [`rootfs_h`]/[`gift2_h`]/[`present_h`] 同槽不同名：spawn 侧同一 gift
/// 位对不同程序承载不同对象（gift3 同款惯例）。
pub fn wm_cli_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（GUI-5：gui-wmd 的 wm 域
/// channel 服务端端——svcmgr wmd arm 建对后随 extras 首位 take 迁入，
/// serve 循环 wm 路经它收 wm 六 op + present/hdi 中继请求；0 = 未交付 =
/// 协议破缺面（EFI 链 wmd 恒有——0 值 eprintln+park 兜底）。与
/// [`rootfs_h`]/[`gift2_h`]/[`present_h`]/[`wm_cli_h`] 同槽不同名：spawn
/// 侧同一 gift 位对不同程序承载不同对象（netd_h/present_srv_h 同款
/// 多产面惯例）。
pub fn wm_srv_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（sim-S1 M2-b：simbattery 的
/// ACK 通道 SEND 端——boot 手搭 simbattery↔task_simcon ACK 对后随 svcmgr
/// 预拉 extras 首位交付，服务逐帧回 9B ACK（宿主 client 读回对拍面，
/// `docs/sim设备通道与契约设计-v1.1.md` §6）；0 = 未交付 = 未在 sim 门相
/// spawn（bsh 手跑/裸相），调用方单行诊断降级 park。与 [`rootfs_h`]/
/// [`gift2_h`]/[`present_h`]/[`wm_cli_h`]/[`wm_srv_h`] 同槽不同名：spawn
/// 侧同一 gift 位对不同程序承载不同对象（多产面惯例）。
pub fn sim_ack_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[1]（gift[5] 位）的 fs 客户端端（P6 A-1：bsh 的 `>`/`cat`/`ls` 走它发
/// RPC；0 = 未交付 = fs 未拉起，调用方降级「fs not available」不死）。
pub fn fs_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// env 块 extras[0]（gift[4] 位）的同槽访问器（app-1：apptomb / 未来生命周期
/// app 的 lifecycle 通道端——svcmgr tomb_selftest 建对后端 B 随 extras 首位
/// 迁入，up/beat/resumed/saved/restored 上报与 PAUSESV1 下行都走它；
/// 0 = 未交付 = 未在生命周期 spawn 面。与 [`rootfs_h`] 族同槽不同名（多产面
/// 惯例）。v0 apptomb 自解析 env 块不经 libc——本访问器为规范 §4.1-5 回调
/// 三口/app-2 的 libc 路备。
pub fn lifecycle_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[0] }
}

/// env 块 extras[1]（gift[5] 位）的同槽访问器（app-1 段 b：墓碑 state VMO
/// ——appd 预建 64KiB 定尺寸（结构性帽）+ commit 后 dup 授子；relaunch 时
/// duplicate(READ|WRITE)（复活者再入 pause 循环写权——草案 v1.2 §4，
/// 不收紧只读）。与 [`fs_h`] 同槽不同名）。
pub fn state_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// fsmgr 仅用：extras = [公共服务端, 私有派生控制端, 可选块服务端]。
/// 不让可选设备改变控制槽。裸 RAM 形的第三槽为空。
pub fn blk_h() -> u32 {
    // SAFETY: crt0 完成初始化后只读。
    unsafe { GIFT_H[4] }
}

/// env 块 extras[1]（gift[5] 位）的同槽访问器（GUI-1 段②：guifbd 的
/// console fan-out 上屏端 endB_fb——svcmgr 预拉 guifbd 时随 extras 次位
/// take 迁入，recv 循环消费 console 转发的输出字节流；0 = 未交付 = 非
/// EFI-GOP 链理论不可达，调用方 park 兜底）。与 [`fs_h`]/[`blk_h`] 同槽
/// 不同名：spawn 侧同一 gift 位对不同程序承载不同对象（extras[0] 的
/// rootfs/gift2 同款惯例）。
pub fn gift3_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// env 块 extras[1]（gift[5] 位）的同槽访问器（GUI-2 段③：gfxdemo 的
/// hdi 域 channel 客户端端——随 gfxdemo 预拉 extras 次位直递，gfxdemo 的
/// REG_VBLANK/VBLANK_WAIT/PREPARE/COMMIT 经它发；0 = 未交付 = 与
/// [`present_h`] 同门降级）。与 [`fs_h`]/[`blk_h`]/[`gift3_h`] 同槽不同
/// 名：spawn 侧同一 gift 位对不同程序承载不同对象。GUI-5 起 gfxdemo 的
/// hdi op 改经 wm 域中继（[`wm_cli_h`] 面），本访问器保留旧注。
pub fn hdi_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// env 块 extras[1]（gift[5] 位）的同槽访问器（GUI-5：gui-inputd 的 wmd
/// 推送 channel 客户端端——svcmgr inputd arm 随 extras 次位追加直递
/// （WMD_PUSH_B 非 0 追加形；0 = 未交付 = wmd 未起，inputd 退单通道现
/// 行为——`wm_push_h()==0` 门控））。与 [`fs_h`]/[`blk_h`]/[`gift3_h`]/
/// [`hdi_h`] 同槽不同名：spawn 侧同一 gift 位对不同程序承载不同对象
/// （多产面惯例）。
pub fn wm_push_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// env 块 extras[1]（gift[5] 位）的同槽访问器（GUI-5：gui-wmd 的
/// wmd↔inputd 推送对服务端端——inputd 的 WM_TABLE_WAIT 在此 park 应答
/// 窗口表快照；0 = 未交付 = [`wm_srv_h`] 同款 eprintln+park 兜底）。与
/// [`fs_h`]/[`blk_h`]/[`gift3_h`]/[`hdi_h`]/[`wm_push_h`] 同槽不同名：
/// spawn 侧同一 gift 位对不同程序承载不同对象（多产面惯例）。
pub fn wm_push_srv_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[1] }
}

/// env 块 extras[2]（gift[6] 位）访问器（A2-3：netd 服务端端 NET_A dup——
/// svcmgr 拉起 bsh 时随 extras 第三位交付；0 = 未交付 = 无 vnet 链
/// （EFI 路/裸跑），socket ABI 与 EVS 静默跳过）。私有应答通道 1b 起
/// 这一端是**共享端**：全系统同一条请求队列与应答队列，两个用途——
/// 登记入口（socket ABI 路径的 RPC 壳经它发 ATTACH——端点选择在 net.rs 的
/// `netd_ep`，即公开面 [`netd_cli_h`] 的取值体）与旧客户端（不经 libc
/// socket ABI 的裸 RPC 方、回退态进程）的共享收发端；「netd 在席」的门
/// （`netd_h() != 0`）也只看它。GUI-2 段③ 起与
/// [`present_srv_h`] 同槽不同名（第三位对 bsh 承载 netd 端 / 对 guifbd
/// 承载 present 服务端端——多产面惯例回填 extras[0]/[1]）。
pub fn netd_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[4] }
}

/// netd 端点句柄（私有应答通道 1b）：[`netd_h`] 在席时登记已决出后该用
/// 的句柄——登记成功返私有客户端端，回退态返共享端（即 [`netd_h`]）；
/// [`netd_h`] 为 0（无 netd gift）返 0。首次调用就地登记（阻塞至 ATTACH
/// 应答或登记帽），所以取到句柄时端点已决出：登记成功的话此后的应答只
/// 会是自己的。**只供 netd RPC 路径**（libc socket ABI 内部与 bsh 的 EVS
/// 自验）：同槽多产面同 [`netd_h`]，非 socket 程序调它会把 ATTACH 发进
/// 别的通道。真身在 `net.rs`（建制、状态机与诊断），此处同名转发。
pub fn netd_cli_h() -> u32 {
    crate::net::netd_cli_h()
}

/// env 块 extras[2]（gift[6] 位）的同槽访问器（GUI-2 段③：guifbd 的
/// present 域 channel 服务端端——svcmgr 预拉 guifbd 时随 extras 第三位
/// take 迁入，serve 循环 present 路经它收 berry-guiproto present RPC；
/// 0 = 未交付 = 协议破缺面（EFI 链 guifbd 恒有——0 值 eprintln+park
/// 兜底）。与 [`netd_h`] 同槽不同名：spawn 侧同一 gift 位对不同程序
/// 承载不同对象（extras[0]/[1] 的多产面惯例同款）。
pub fn present_srv_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[4] }
}

/// env 块 extras[2]（gift[6] 位）的同槽访问器（GUI-5：gui-wmd 的 present
/// 域 channel 客户端端——**guifbd 客户端端换手件**：GUI-2 段③ 随 gfxdemo
/// 直递的客户端端，GUI-5 起改随 wmd extras 第三位直递，present 六 op 透
/// 传中继经它发（启动序②RELEASE_WAIT 清前世孤儿别名 / ③GETINFO 缓存
/// 几何 + 运行期逐调用中继——真值源恒 guifbd）；0 = 未交付 =
/// [`wm_srv_h`] 同款 eprintln+park 兜底）。与 [`netd_h`]/
/// [`present_srv_h`] 同槽不同名：spawn 侧同一 gift 位对不同程序承载
/// 不同对象（多产面惯例）。
pub fn wm_present_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[4] }
}

/// env 块 extras[2]（gift[6] 位）的同槽访问器（GUI-8 段②：berry-launcher
/// 的 app 域 channel 客户端端——svcmgr launcher arm 门内 `channel_pair()`
/// 建对后客户端端随 extras 第三位直递，launcher 经它发 berry-appproto
/// APP_LIST/APP_SPAWN RPC（GUI-8 草案 §5；服务端 = svcmgr 稳态 serve
/// 常驻第二通道）；0 = 未交付 = app 域面缺，非 launcher 程序恒 0）。槽序
/// 固定注记：launcher extras 前缀紧致装配 wm→fs→app→input（[`wm_cli_h`]
/// /[`fs_h`]/[`app_cli_h`]/[`input_h`] 四访问器面），app 恒在 extras[2]
/// ——fs 缺席的 recipe 现不存在。与 [`netd_h`]/[`present_srv_h`]/
/// [`wm_present_h`] 同槽不同名：spawn 侧同一 gift 位对不同程序承载不同
/// 对象（多产面惯例）。dormant 访问器——段③ launcher 主体才消费（RPC
/// 面随段③ 接线），段② 先落编译面。
pub fn app_cli_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[4] }
}

/// env 块 extras[3]（gift[7] 位）访问器（GUI-4 段②：input 域 channel
/// 客户端端 INPUT_A dup——svcmgr 拉起 bsh 时随 extras 第四位交付，bsh 的
/// `inputpoll` 经它发 berry-guiproto INPUT_POLL RPC；0 = 未交付 = inputd
/// 未起（裸/B4/EFI 拓扑），调用方静默降级）。GUI-2 段③ 起与
/// [`hdi_srv_h`] 同槽不同名（第四位对 bsh 承载 input 端 / 对 guifbd
/// 承载 hdi 服务端端——netd_h/present_srv_h 同款）。
pub fn input_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[5] }
}

/// env 块 extras[3]（gift[7] 位）的同槽访问器（GUI-2 段③：guifbd 的
/// hdi 域 channel 服务端端——随 guifbd extras 第四位 take 迁入，serve
/// 循环 hdi 路经它收软 vsync 四 op（REG_VBLANK/VBLANK_WAIT/PREPARE/
/// COMMIT）；0 = 未交付 = [`present_srv_h`] 同款 eprintln+park 兜底）。
/// 与 [`input_h`] 同槽不同名：spawn 侧同一 gift 位对不同程序承载不同
/// 对象（netd_h/present_srv_h 同款）。
pub fn hdi_srv_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[5] }
}

/// env 块 extras[3]（gift[7] 位）的同槽访问器（GUI-5：gui-wmd 的 hdi 域
/// channel 客户端端——present 换手同款（guifbd 客户端端换手件），hdi 四
/// op 透传中继经它发；0 = 未交付 = [`wm_srv_h`] 同款 eprintln+park 兜
/// 底）。与 [`input_h`]/[`hdi_srv_h`] 同槽不同名：spawn 侧同一 gift 位对
/// 不同程序承载不同对象（多产面惯例）。
pub fn wm_hdi_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[5] }
}

pub fn stack_top() -> usize {
    unsafe { STACK_TOP }
}

// —— T-1 自描述对访问器（pthread.rs 消费）——

/// env 块 gift[2] 的**自身 Process** handle（MANAGE|DUPLICATE dup——
/// `pthread_create` 经它 `thread_create` 拉兄弟线程）。0 = 未交付（老
/// spawn 面）= `pthread_create` 返 EAGAIN（std Builder::spawn 走 Err）。
pub fn self_proc_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[2] }
}

/// env 块 gift[3] 的**自身 root Vmar** handle（MAP|MANAGE|DUPLICATE dup
/// ——子线程栈 `vmar_map`/join `vmar_unmap` 面）。0 = 未交付，同 EAGAIN 守门。
pub fn self_vmar_h() -> u32 {
    // SAFETY: 只读；唯一写点在 crt0 `berry_libc_boot`（先于 main）。
    unsafe { GIFT_H[3] }
}

/// console 发送（尽力面）：结果丢弃——abort/assert 与 SIGABRT 默认终止档的
/// 诊断行、simbattery 标记行的消费形（终止路径与 best-effort 标记无错误处置
/// 面）。数据面写者（write/writev/fwrite/fprintf）走 [`console_write_status`]。
pub fn console_write(bytes: &[u8]) {
    console_write_status(bytes);
}

/// console 发送本体：分片 ≤192B 加 EBUSY 阻塞等 WRITABLE（见模块头契约）；
/// **非 BUSY 错误即放弃本次写**——返回 `(已入队字节数, Some(errno))`，全部
/// 写完返回 `(bytes.len(), None)`。分片是原子单位（channel_send 单发全有或全
/// 无）：出错分片整片不入队，其前已入队分片不回滚（POSIX write 部分写语义
/// ——短计返回，错误留待下一次写报告）。
pub fn console_write_status(bytes: &[u8]) -> (usize, Option<c_int>) {
    let mut off = 0usize;
    while off < bytes.len() {
        let n = core::cmp::min(192, bytes.len() - off);
        let p = unsafe { bytes.as_ptr().add(off) };
        let mut deadline = 0u64;
        loop {
            let s = berry_channel_send(unsafe { CONSOLE_H }, p, n, ptr::null(), 0);
            if s == 0 {
                break;
            }
            if s != BERRY_ERR_BUSY {
                // 非 BUSY：重试无出路——对端 DEAD（-EBADSTATE：读端已全关，
                // 管道下游早退或父壳关读端）时重发恒错，原地重试是热自旋
                // （写者从睡等退化为永久占满时间片）；句柄无效、缓冲不可访问
                // 同理。放弃本次写，errno 交调用方（EPIPE/EFAULT/EIO）。
                return (off, Some(send_errno(s)));
            }
            // -EBUSY（满）：阻塞等 WRITABLE（10s 帽，醒来/超时都重臂）——
            // 雷 2：自旋者永不出 runqueue，长跑饱和下结构性饿死。
            if deadline == 0 {
                let mut now = 0u64;
                if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                    continue; // 时钟不可用：退化为自旋（EL0 可抢占 = 有界）
                }
                deadline = now + 10_000_000_000;
            }
            let mut obs = 0u64;
            let _ = berry_object_wait_one(
                unsafe { CONSOLE_H },
                SIGNAL_WRITABLE,
                deadline,
                &mut obs,
            );
            deadline = 0; // 重臂（命中后若仍满则续等——公平排队）
        }
        off += n;
    }
    (bytes.len(), None)
}

/// `channel_send` 非 BUSY 状态 → errno（F182）：对端 DEAD 映 EPIPE（POSIX
/// `write` 对无读者管道的钦定码）；缓冲不可访问映 EFAULT；其余（句柄无效
/// `-EBADF`、权限 `-EACCES`、参数 `-EINVAL` 等结构性不可达面）映 EIO。
fn send_errno(s: Status) -> c_int {
    match s {
        BERRY_ERR_BAD_STATE => crate::EPIPE,
        BERRY_ERR_FAULT => crate::EFAULT,
        _ => crate::EIO,
    }
}

/// 写侧致命错误的 POSIX 信号面（F182）：仅 EPIPE 发 SIGPIPE——默认动作终止 =
/// 退出码 141（128 加 SIGPIPE）；SIG_IGN 或 handler（Rust std 启动即 SIG_IGN）
/// 则照常返回，调用方得 -1/EPIPE。其余 errno 不发信号。
pub(crate) fn pipe_signal(err: c_int) {
    if err == crate::EPIPE {
        crate::signal::raise(berry_signal::SIGPIPE);
    }
}

#[inline]
fn fd_ok(fd: c_int) -> bool {
    (0..=2).contains(&fd)
}

// —— console 别名面（C-2c 挂账刀：fcntl F_DUPFD/F_DUPFD_CLOEXEC 的 fd
//    0/1/2 克隆——uu_head stdin 路径 try_clone_to_owned 的真身）——
// 别名槽与 fd 表（fd 3+）共享同一段编号空间、双侧 alloc 互让（正方向
// `AliasTable::alloc` 跳 FDT 在册位 / 反方向 `FdTable::alloc_skipping`
// 跳别名在册位——同号双语义 = read/write 先撞别名翻译、FDT 表项结构性
// 不可达的静默错，双侧防线在 berry-fsclient host 测试钉板）。别名无独立
// 状态：read/write/writev/isatty 先翻译回底 fd 走 console 原路径（共享
// PEND 残段——与 POSIX dup 共享 file description 同义）；close 摘槽即
// 成功（console 是进程级资产，同 close(1) 不真关口径）；lseek = ESPIPE
// （console 非 seekable——uu_head stream_position 失败即走缓冲回退路，
// 译成功 = 静默错位，fs.rs 闸）。
static mut ALIASES: AliasTable = AliasTable::new();

/// 别名 → 底 fd：非别名 = None。pub(crate)：fcntl 分发（stubs.rs）与
/// lseek 闸（fs.rs）/open 避位（fs.rs）用。
pub(crate) fn alias_base(fd: c_int) -> Option<c_int> {
    // SAFETY: 只读；唯一写点 = fcntl（stubs.rs，单线程 lib.rs ABI 口径）。
    unsafe { ALIASES.base_of(fd) }
}

/// fcntl F_DUPFD 面：console `base`（0/1/2）装一条 ≥`start` 的最低可用
/// 别名（满表/段帽尽 = None → 调用方 EMFILE）。
pub(crate) fn alias_alloc(base: c_int, start: c_int) -> Option<c_int> {
    // SAFETY: 单线程 static mut 直写（lib.rs ABI 口径）；FDT 只读借用。
    unsafe { ALIASES.alloc(base, start, &*core::ptr::addr_of!(crate::fs::FDT)) }
}

/// 摘别名槽（close 面）：Some(base) = 别名已摘 / None = 非别名。
pub(crate) fn alias_take(fd: c_int) -> Option<c_int> {
    // SAFETY: 单线程 static mut 直写（同上）。
    unsafe { ALIASES.take(fd) }
}

#[no_mangle]
pub extern "C" fn write(fd: c_int, buf: *const c_void, n: size_t) -> ssize_t {
    let r = write_inner(fd, buf, n);
    crate::signal::may_dispatch(); // A7-4 ③b：公共入口投递点（§3.3）
    r
}

fn write_inner(fd: c_int, buf: *const c_void, n: size_t) -> ssize_t {
    // 别名先翻译回底 fd（console 克隆——别名无独立状态，见别名面注释）。
    let fd = alias_base(fd).unwrap_or(fd);
    if !fd_ok(fd) {
        // socket 段（15..=22，A3-2）：分派先于 fs（两段无交集，先判 =
        // 归属谓词显式化）；sock_send 收口 EBADF/分片/部分写语义。
        if crate::net::sock_valid(fd) {
            return crate::net::sock_send(fd, buf as *const u8, n);
        }
        // epoll 段（23..=26，A4-1）：epoll fd 不可写（Linux 同款 EINVAL
        // ——interest 注册只走 epoll_ctl）。
        if crate::net::epoll_valid(fd) {
            crate::set_errno(crate::EINVAL);
            return -1;
        }
        // fd≥3 = fs-backed 写（fs.rs 收口 EBADF/游标/分片 PUT）；fd<0 同落
        // 那边的 EBADF 面。
        return crate::fs::write_fd(fd, buf, n);
    }
    if n == 0 {
        return 0;
    }
    let bytes = unsafe { core::slice::from_raw_parts(buf as *const u8, n) };
    let (w, e) = console_write_status(bytes);
    match e {
        None => n as ssize_t,
        Some(err) => {
            if w > 0 {
                return w as ssize_t; // 部分写：短计返回，错误留待下一次写报告
            }
            pipe_signal(err);
            crate::set_errno(err);
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn writev(fd: c_int, iov: *const Iovec, cnt: c_int) -> ssize_t {
    let r = writev_inner(fd, iov, cnt);
    crate::signal::may_dispatch(); // A7-4 ③b：公共入口投递点（§3.3，修复轮补）
    r
}

fn writev_inner(fd: c_int, iov: *const Iovec, cnt: c_int) -> ssize_t {
    // 别名先翻译（同 write——console 克隆共底 fd）。
    let fd = alias_base(fd).unwrap_or(fd);
    if !fd_ok(fd) {
        // socket 段（A3-2）：逐 iov 走 sock_send（部分写返回已写量——
        // fs 路同语义）。
        if crate::net::sock_valid(fd) {
            if cnt <= 0 {
                return 0;
            }
            let mut total: ssize_t = 0;
            for i in 0..cnt as usize {
                let v = unsafe { &*iov.add(i) };
                if v.len > 0 {
                    let r = crate::net::sock_send(fd, v.base as *const u8, v.len);
                    if r < 0 {
                        return if total > 0 { total } else { -1 };
                    }
                    total += r;
                }
            }
            return total;
        }
        // epoll 段（A4-1）：不可写（write 同款 EINVAL）。
        if crate::net::epoll_valid(fd) {
            crate::set_errno(crate::EINVAL);
            return -1;
        }
        // fs-backed：逐 iov 走 fs 写（部分写返回已写量——write_fd 同语义）。
        if cnt <= 0 {
            return 0;
        }
        let mut total: ssize_t = 0;
        for i in 0..cnt as usize {
            let v = unsafe { &*iov.add(i) };
            if v.len > 0 {
                let r = crate::fs::write_fd(fd, v.base as *const c_void, v.len);
                if r < 0 {
                    return if total > 0 { total } else { -1 };
                }
                total += r;
            }
        }
        return total;
    }
    if cnt <= 0 {
        return 0;
    }
    // 逐 iov 直写（不对齐组装缓冲——std 的 writev 用于拼接，逐段语义等价）
    let mut total: ssize_t = 0;
    for i in 0..cnt as usize {
        let v = unsafe { &*iov.add(i) };
        if v.len > 0 {
            let bytes = unsafe { core::slice::from_raw_parts(v.base as *const u8, v.len) };
            let (w, e) = console_write_status(bytes);
            total += w as ssize_t;
            if let Some(err) = e {
                if total > 0 {
                    return total; // 部分写：短计返回
                }
                pipe_signal(err);
                crate::set_errno(err);
                return -1;
            }
        }
    }
    total
}

#[repr(C)]
pub struct Iovec {
    pub base: *mut c_void,
    pub len: size_t,
}

// —— stdin 面（d-3b）：fd 0 → env 块 stdin 端（channel recv）——
// EOF 约定 = **零长消息**（feeder 发完数据压一条 0 字节消息；v1 无对端
// 关闭检测——3-4b 诚实缺口，消息层约定补）。消息粒度 ≠ read 粒度：一次
// read 要得少，残段留 PEND 静态缓冲下次先出。
static mut PEND: [u8; 256] = [0; 256];
static mut PEND_LEN: usize = 0;
static mut PEND_OFF: usize = 0;

#[no_mangle]
pub extern "C" fn read(fd: c_int, buf: *mut c_void, n: size_t) -> ssize_t {
    let r = read_inner(fd, buf, n);
    crate::signal::may_dispatch(); // A7-4 ③b：公共入口投递点（§3.3）
    r
}

fn read_inner(fd: c_int, buf: *mut c_void, n: size_t) -> ssize_t {
    // 别名先翻译回底 fd（fd 0 克隆共享 PEND 残段——与 POSIX dup 共享
    // file description 同义：uu_head 经别名读到的与直读 fd 0 是同一条流）。
    let fd = alias_base(fd).unwrap_or(fd);
    unsafe {
        if fd != 0 {
            // socket 段（A3-2）：分派先于 fs（同 write）。n==0 由 sock_recv
            // 入口收口（POSIX recv 零长读 = 0）。
            if crate::net::sock_valid(fd) {
                return crate::net::sock_recv(fd, buf as *mut u8, n);
            }
            // epoll 段（A4-1）：epoll fd 不可读（Linux 同款 EINVAL——收割
            // 只走 epoll_wait）。
            if crate::net::epoll_valid(fd) {
                crate::set_errno(crate::EINVAL);
                return -1;
            }
            // fd≥3 = fs-backed 读（fs.rs 收口 EBADF/RA 预读）；fd 1/2 在那边
            // 落同一 EBADF 面（不在册）——旧「1/2 只写：读方向诚拒」零漂移。
            return crate::fs::read_fd(fd, buf, n);
        }
        if n == 0 {
            return 0;
        }
        // 残段优先（上一条消息没读完的部分）。
        if PEND_LEN > PEND_OFF {
            let avail = PEND_LEN - PEND_OFF;
            let c = core::cmp::min(n, avail);
            ptr::copy_nonoverlapping(PEND.as_ptr().add(PEND_OFF), buf as *mut u8, c);
            PEND_OFF += c;
            return c as ssize_t;
        }
        let h = STDIN_H;
        if h == 0 {
            return 0; // env 块无 stdin 端 = /dev/null 语义
        }
        let mut msg = [0u8; 256];
        let mut nhd = 0usize;
        #[cfg(not(all(feature = "x86-guest-input", target_arch = "x86_64", target_env = "musl")))]
        let mut deadline = 0u64;
        loop {
            let mut nb = msg.len();
            let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, ptr::null_mut(), &mut nhd);
            if s == 0 {
                if nb == 0 {
                    return 0; // EOF 约定：零长消息
                }
                let c = core::cmp::min(n, nb);
                ptr::copy_nonoverlapping(msg.as_ptr(), buf as *mut u8, c);
                if nb > c {
                    let rest = nb - c; // ≤ 256 = PEND 容量
                    PEND[..rest].copy_from_slice(&msg[c..nb]);
                    PEND_LEN = rest;
                    PEND_OFF = 0;
                }
                return c as ssize_t;
            }
            // Only the x86 input experiment lacks a monotonic clock. Wait
            // indefinitely for the delivered handle; never guess a slot ID.
            #[cfg(all(feature = "x86-guest-input", target_arch = "x86_64", target_env = "musl"))]
            {
                let mut obs = 0u64;
                if s != berry_sys::BERRY_ERR_AGAIN
                    || berry_object_wait_one(h, SIGNAL_READABLE, u64::MAX, &mut obs) != 0
                    || obs & SIGNAL_READABLE == 0 {
                    crate::set_errno(crate::EIO);
                    return -1;
                }
            }
            #[cfg(not(all(feature = "x86-guest-input", target_arch = "x86_64", target_env = "musl")))]
            {
                // 空队：阻塞等 READABLE（10s 帽）。超时 = feeder 断供（协议破缺）
                // → EOF 化返 0：调用方读短 → 断言炸 → 标记缺失兜底（loud）。
                if deadline == 0 {
                    let mut now = 0u64;
                    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                        crate::set_errno(crate::EINVAL);
                        return -1;
                    }
                    deadline = now + 10_000_000_000;
                }
                let mut obs = 0u64;
                if berry_object_wait_one(h, SIGNAL_READABLE, deadline, &mut obs) != 0 {
                    return 0;
                }
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn close(fd: c_int) -> c_int {
    // 别名：摘槽即成功（console 是进程级资产——close(1) 不真关同口径）。
    if alias_take(fd).is_some() {
        return 0;
    }
    if fd_ok(fd) {
        return 0; // console handle 是进程级资产，close(1) 不真关
    }
    // socket 段（A3-2）：摘表 + best-effort CLOSE RPC（vnet 侧会话槽
    // 回收——不弃 = 会话表真容量位泄漏；net.rs 收口，恒返 0 面）。
    if crate::net::sock_valid(fd) {
        return crate::net::sock_close(fd);
    }
    // epoll 段（A4-1）：释槽 + interest 全清（net.rs 收口；段内空槽
    // EBADF）。
    if crate::net::epoll_valid(fd) {
        return crate::net::epoll_close(fd);
    }
    // fd≥3 = fs-backed：摘表 + 可写 fd 的 close 即 commit（裁决 2）。
    crate::fs::close_fd(fd)
}

#[no_mangle]
pub extern "C" fn isatty(fd: c_int) -> c_int {
    // 别名先翻译（console 克隆与底 fd 同判定——恒 ENOTTY，v1 诚实面）。
    let fd = alias_base(fd).unwrap_or(fd);
    if !fd_ok(fd) && !crate::fs::fd_valid(fd) && !crate::net::sock_valid(fd) {
        crate::set_errno(crate::EBADF);
        return 0;
    }
    crate::set_errno(crate::ENOTTY);
    0 // v1 诚实面：非 tty（console 同面；fs fd / socket fd 亦非 tty）
}

// —— FILE / stdio ——

static mut STDERR_FILE: FILE = FILE { fd: 2, _pad: 0 };
static mut STDOUT_FILE: FILE = FILE { fd: 1, _pad: 0 };

/// musl 形状：`stderr`/`stdout` 是值为 `FILE *` 的全局变量（boot 落种，
/// 见 `berry_libc_boot`）。
#[no_mangle]
pub static mut stderr: *mut FILE = ptr::null_mut();
#[no_mangle]
pub static mut stdout: *mut FILE = ptr::null_mut();

#[no_mangle]
pub extern "C" fn fileno(f: *mut FILE) -> c_int {
    if f.is_null() {
        return -1;
    }
    unsafe { (*f).fd }
}

#[no_mangle]
pub extern "C" fn fdopen(fd: c_int, _mode: *const c_char) -> *mut FILE {
    if !fd_ok(fd) {
        crate::set_errno(crate::EBADF);
        return ptr::null_mut();
    }
    let p = crate::alloc::malloc(core::mem::size_of::<FILE>());
    if p.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        *(p as *mut FILE) = FILE { fd, _pad: 0 };
    }
    p as *mut FILE
}

#[no_mangle]
pub extern "C" fn fwrite(ptr_: *const c_void, size: size_t, nmemb: size_t, f: *mut FILE) -> size_t {
    if f.is_null() || size == 0 || nmemb == 0 {
        return 0;
    }
    let fd = unsafe { (*f).fd };
    if !fd_ok(fd) {
        crate::set_errno(crate::EBADF);
        return 0;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr_ as *const u8, size * nmemb) };
    let (w, e) = console_write_status(bytes);
    match e {
        None => nmemb,
        Some(err) => {
            let items = w / size;
            if items == 0 {
                pipe_signal(err);
                crate::set_errno(err);
            }
            items
        }
    }
}

#[no_mangle]
pub extern "C" fn fflush(_f: *mut FILE) -> c_int {
    0 // 直通写，无缓冲可冲
}

#[no_mangle]
pub extern "C" fn fclose(_f: *mut FILE) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn feof(_f: *mut FILE) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn fread(_p: *mut c_void, _size: size_t, _nmemb: size_t, _f: *mut FILE) -> size_t {
    0
}

#[no_mangle]
pub extern "C" fn fseek(_f: *mut FILE, _off: c_long, _whence: c_int) -> c_int {
    crate::set_errno(crate::ESPIPE);
    -1
}

#[no_mangle]
pub extern "C" fn ftell(_f: *mut FILE) -> c_long {
    crate::set_errno(crate::ESPIPE);
    -1
}

// —— 死亡面（Plan B v0.5：exit 族接真 0x33——EOF 先行 + `berry_process_exit`。
// EOF 在退出**前**补发（d-3c 收端约定不变：收端收齐零长消息即知输出终了，
// 不赌进程死序）；`park` 保留给「协议破缺面」的兜底（argc=0/console=0 类
// boot 破缺——退出路径依赖表内 handle，破缺语境不敢假设可用）——

#[no_mangle]
pub extern "C" fn exit(code: c_int) -> ! {
    send_stdout_eof();
    berry_sys::berry_process_exit(code)
}

#[no_mangle]
pub extern "C" fn _exit(code: c_int) -> ! {
    send_stdout_eof();
    berry_sys::berry_process_exit(code)
}

#[no_mangle]
pub extern "C" fn abort() -> ! {
    // A7-4 ③b：abort 语义 = raise(SIGABRT)——被 catch 则进 handler，
    // handler 返回后仍终止（musl 口径：abort 流程不因 handler 返回而
    // 续命）；IGN/DFL 汇入终止路径（dispatch 内 DFL 终止档自带
    // `abort\n` 诊断 + exit(134) 不返，此后的兜底只罩 Call-返回档）。
    // POSIX/C11 钦定（修复轮补，对抗审查 finding）：raise 前先解除
    // SIGABRT 阻塞——block 态下 raise 只落 held、handler 永不执行；
    // 旧 pending 位随 take_total 归并一并送达。
    crate::signal::abort_unblock_sigabrt();
    let _ = crate::signal::raise(crate::signal::SIGABRT);
    console_write(b"abort\n");
    send_stdout_eof();
    berry_sys::berry_process_exit(134) // 128+SIGABRT 惯例码
}

/// atexit 注册表（32 槽，登记不执行——std 的 flush 在 lang_start 收尾侧，
/// 不经 atexit；留表是为了「谎报成功」的同时不砸未来真调用者）。
const ATEXIT_MAX: usize = 32;
static mut ATEXIT_TAB: [usize; ATEXIT_MAX] = [0; ATEXIT_MAX];
static mut ATEXIT_N: usize = 0;

#[no_mangle]
pub extern "C" fn atexit(f: extern "C" fn()) -> c_int {
    unsafe {
        if ATEXIT_N < ATEXIT_MAX {
            ATEXIT_TAB[ATEXIT_N] = f as usize;
            ATEXIT_N += 1;
            return 0;
        }
    }
    -1
}

#[no_mangle]
pub extern "C" fn __assert_fail(
    expr: *const c_char,
    file: *const c_char,
    line: c_int,
    _func: *const c_char,
) -> ! {
    console_write(b"assert failed: ");
    unsafe {
        let e = core::slice::from_raw_parts(expr as *const u8, crate::strmem::strlen(expr));
        console_write(e);
        console_write(b" at ");
        let f = core::slice::from_raw_parts(file as *const u8, crate::strmem::strlen(file));
        console_write(f);
    }
    console_write(b":");
    let mut buf = [0u8; 24];
    let s = crate::vprintf::utoa_dec(line as u64, &mut buf);
    console_write(s);
    console_write(b"\n");
    exit(134) // assert 失败 = abort 同码（glibc 语义）
}
