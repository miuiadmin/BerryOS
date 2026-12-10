//! Wave 0 W0-8c：内核密码学级 ChaCha20 CSPRNG（零 `unsafe`、零 `static mut`、前向安全快擦除）。
//!
//! 熵源融合：
//! 1. 入口首参 `x0` 的地址值（形参仍叫 `boot_seed`）：EFI 路是 handoff 页、非 EFI 路是 DTB
//!    的地址——按地址抖动计，不是 bootloader 交接种子（那一路按设计走 handoff，不走这个形参）；
//! 2. ARMv8.5 硬件真随机指令 `RNDR`（经 `ID_AA64ISAR0_EL1.RNDR` 探测，ARMv8.0 自动降级）；
//! 3. 高精度 `CNTVCT_EL0` 计数与栈地址抖动（启动期混入；每次抽取再混一次计数与 `RNDR` 样本）。
//!
//! 算法（RFC 8439 ChaCha20 20 轮 + Fast-Key-Erasure）：
//! 每次 [`draw`] 生成密钥流时，先用首 32 字节原地覆写 256-bit 主密钥并推进 64-bit 计数器，
//! 使未来状态泄露亦无法反推此前输出的随机数。
//!
//! **编译期已知答案钉板**（文件末尾）：块函数与抽取的纯核心按 RFC 8439 的向量随内核一起
//! const 求值，零运行时成本。开机自检里那一条「两抽非零且互异」抓不出旋转位数、轮结构、
//! 状态布局、哪半块出得去这一类写错——输出照样「像随机」。

use berry_hal_aarch64 as hal;
use berry_hal_aarch64::kern_lock::TicketSpinLock as SpinLock;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// 单次 `sys_cprng_draw` 最大抽取字节数（对齐 Zircon `ZX_CPRNG_DRAW_MAX_LEN` 语义扩展至 4 KiB）。
pub const CPRNG_MAX_DRAW: usize = 4096;

/// ChaCha20 常量 `"expand 32-byte k"`。
const SIGMA: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// CSPRNG 状态互斥公平 FIFO Ticket 自旋锁（64B 缓存行对齐；#62 Lock-Model Wave 2 升级自 TTAS `AtomicBool`）。
static CPRNG_LOCK: SpinLock = SpinLock::new();
static CPRNG_KEY: [AtomicU32; 8] = [
    AtomicU32::new(0x243f_6a88),
    AtomicU32::new(0x85a3_08d3),
    AtomicU32::new(0x1319_8a2e),
    AtomicU32::new(0x0370_7344),
    AtomicU32::new(0xa409_3822),
    AtomicU32::new(0x299f_31d0),
    AtomicU32::new(0x082e_fa98),
    AtomicU32::new(0xec4e_6c89),
];
static CPRNG_COUNTER: AtomicU64 = AtomicU64::new(1);

/// [`CPRNG_LOCK`] 的 RAII irqsave 持锁守卫：自动保存/屏蔽 `DAIF` 并公平取锁，
/// 析构时释放 Ticket 锁并逐位恢复入口 `DAIF`（早退路径永不漏锁，内嵌 `!Send` 禁跨核移交）。
#[must_use]
struct CprngLockGuard {
    saved_daif: u64,
    _not_send: PhantomData<*const ()>,
}

#[inline]
fn cprng_lock() -> CprngLockGuard {
    let saved_daif = hal::irq_save();
    hal::disable_irq();
    CPRNG_LOCK.acquire();
    CprngLockGuard {
        saved_daif,
        _not_send: PhantomData,
    }
}

impl Drop for CprngLockGuard {
    #[inline]
    fn drop(&mut self) {
        CPRNG_LOCK.release();
        hal::irq_restore(self.saved_daif);
    }
}

/// ChaCha20 的四分之一轮（RFC 8439 §2.1.1）。`const fn` 只为让块函数能在编译期被钉板。
#[inline]
const fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// ChaCha20 块函数（RFC 8439 §2.3）：状态字 0..4 是 SIGMA、4..12 是 key、12..14 是 64 位
/// 计数（低字在前）、14..16 是 64 位 nonce；返回 20 轮之后加回初态的 16 个字，输出时按小端
/// 序列化。RFC 的向量用 96 位 nonce，摆进这个布局时 nonce 的头一个字落在计数的高字上
/// （见文件末尾的钉板）。
const fn chacha20_block(key: &[u32; 8], counter: u64, nonce: [u32; 2]) -> [u32; 16] {
    let init = [
        SIGMA[0],
        SIGMA[1],
        SIGMA[2],
        SIGMA[3],
        key[0],
        key[1],
        key[2],
        key[3],
        key[4],
        key[5],
        key[6],
        key[7],
        counter as u32,
        (counter >> 32) as u32,
        nonce[0],
        nonce[1],
    ];
    let mut x = init;
    // （`const fn` 里不能 for 区间——计数循环都写成 while。）
    let mut round = 0;
    while round < 10 {
        // 列轮
        quarter_round(&mut x, 0, 4, 8, 12);
        quarter_round(&mut x, 1, 5, 9, 13);
        quarter_round(&mut x, 2, 6, 10, 14);
        quarter_round(&mut x, 3, 7, 11, 15);
        // 对角轮
        quarter_round(&mut x, 0, 5, 10, 15);
        quarter_round(&mut x, 1, 6, 11, 12);
        quarter_round(&mut x, 2, 7, 8, 13);
        quarter_round(&mut x, 3, 4, 9, 14);
        round += 1;
    }
    let mut i = 0;
    while i < 16 {
        x[i] = x[i].wrapping_add(init[i]);
        i += 1;
    }
    x
}

fn load_key() -> [u32; 8] {
    let mut k = [0u32; 8];
    for i in 0..8 {
        k[i] = CPRNG_KEY[i].load(Ordering::Relaxed);
    }
    k
}

fn store_key(k: &[u32; 8]) {
    for i in 0..8 {
        CPRNG_KEY[i].store(k[i], Ordering::Relaxed);
    }
}

/// 在持锁状态下向主密钥混入 256-bit 熵并通过一次 ChaCha20 轮换更新主密钥。
fn mix_locked(entropy: [u64; 4]) {
    let mut k = load_key();
    for i in 0..4 {
        k[i * 2] ^= entropy[i] as u32;
        k[i * 2 + 1] ^= (entropy[i] >> 32) as u32;
    }
    let ctr = CPRNG_COUNTER.fetch_add(1, Ordering::Relaxed);
    let blk = chacha20_block(&k, ctr, [entropy[0] as u32, entropy[1] as u32]);
    store_key(&next_key_of(&blk));
}

/// 启动期初始化熵池：融合入口地址 `boot_seed`（见模块头第 1 条）、硬件 `RNDR`（如在席）、
/// `CNTVCT_EL0` 与栈地址抖动。
pub fn init(boot_seed: u64) {
    let guard = cprng_lock();
    let t0 = hal::timer::cntvct();
    let r0 = hal::uaccess::try_rndr().unwrap_or(t0.rotate_left(19) ^ 0x9E37_79B9_7F4A_7C15);
    let r1 = hal::uaccess::try_rndr()
        .unwrap_or(hal::timer::cntvct() ^ (&guard as *const CprngLockGuard as u64));
    let r2 = hal::uaccess::try_rndr().unwrap_or(boot_seed.rotate_left(27) ^ hal::timer::cntfrq());
    let r3 = hal::uaccess::try_rndr()
        .unwrap_or(hal::timer::cntvct().wrapping_mul(0xBF58_476D_1CE4_E5B9));
    mix_locked([boot_seed ^ r0, t0 ^ r1, r2, r3]);
}

/// 从内核 CSPRNG 抽取密码学级随机字节（自带 Fast-Key-Erasure 前向安全擦除）。
pub fn draw(out: &mut [u8]) {
    if out.is_empty() {
        return;
    }
    let _guard = cprng_lock();
    // 每次抽取轻混实时时钟与可选硬件 RNDR 样本
    let live = hal::timer::cntvct();
    let hw = hal::uaccess::try_rndr().unwrap_or(live.rotate_left(13));
    let mut key = load_key();
    key[0] ^= live as u32;
    key[1] ^= (live >> 32) as u32;
    key[2] ^= hw as u32;
    key[3] ^= (hw >> 32) as u32;
    let nonce = [(live ^ hw) as u32, ((live ^ hw) >> 32) as u32];

    // 第一块输出的前 32 字节立刻用于覆写下代主密钥（Fast-Key-Erasure），后 32 字节供输出；
    // 全貌在纯函数 [`expand`] 里（编译期钉板的对象）。
    let ctr0 = CPRNG_COUNTER.load(Ordering::Relaxed);
    let (next_key, ctr) = expand(out, &key, ctr0, nonce);

    store_key(&next_key);
    CPRNG_COUNTER.store(ctr, Ordering::Relaxed);
}

/// 一次抽取的纯核心（Fast-Key-Erasure 全貌——编译期钉板的对象）：以计数 `ctr0` 出一块
/// rekey 块，它的**前 32 字节是下代主密钥**（[`next_key_of`]）、不出；输出由 [`emit`]
/// 装配（从 rekey 块的后半段起，其后从计数 `ctr0 + 1` 起）。返回（下代主密钥，用尽后的
/// 下一个计数）。把本次熵掺进 `key`、把这两样写回全局，是调用方 [`draw`] 的事。
const fn expand(out: &mut [u8], key: &[u32; 8], ctr0: u64, nonce: [u32; 2]) -> ([u32; 8], u64) {
    let rekey_blk = chacha20_block(key, ctr0, nonce);
    let next_key = next_key_of(&rekey_blk);
    let ctr = emit(out, key, ctr0.wrapping_add(1), nonce, &rekey_blk);
    (next_key, ctr)
}

/// 下代主密钥 = rekey 块的前 32 字节（字 0..8）。Fast-Key-Erasure：出得去的只有这块的
/// 后半段（见 [`emit`]）——留给下代密钥的那 32 字节哪一次抽取都不输出。
const fn next_key_of(rekey_blk: &[u32; 16]) -> [u32; 8] {
    let mut k = [0u32; 8];
    let mut i = 0;
    while i < 8 {
        k[i] = rekey_blk[i];
        i += 1;
    }
    k
}

/// 把 `w` 的小端 4 字节写进 `out[pos..]`，至多写到 `out` 末尾；返回写了几个字节
/// （调用方保证 `pos < out.len()`）。
const fn put_word(out: &mut [u8], pos: usize, w: u32) -> usize {
    let b = w.to_le_bytes();
    let room = out.len() - pos;
    let n = if room < 4 { room } else { 4 };
    let mut k = 0;
    while k < n {
        out[pos + k] = b[k];
        k += 1;
    }
    n
}

/// 输出装配（纯函数——Fast-Key-Erasure 的「擦除」在这里）：`rekey_blk` 是计数 `ctr - 1`
/// 的那一块，它的前 32 字节留给下代主密钥、**不出**；输出先取它的后 32 字节，写不满再从
/// 计数 `ctr` 起整块产出，写满 `out` 即停（末块多余的密钥流丢弃——RFC 8439 §2.4）。返回
/// 用尽后的下一个计数。只由 [`expand`] 调。
const fn emit(
    out: &mut [u8],
    key: &[u32; 8],
    mut ctr: u64,
    nonce: [u32; 2],
    rekey_blk: &[u32; 16],
) -> u64 {
    let mut pos = 0;
    // 先出 rekey 块的后半段（字 8..16）。
    let mut j = 8;
    while j < 16 && pos < out.len() {
        pos += put_word(out, pos, rekey_blk[j]);
        j += 1;
    }
    // 余下部分按 64 字节块连续产出。
    while pos < out.len() {
        let blk = chacha20_block(key, ctr, nonce);
        ctr = ctr.wrapping_add(1);
        let mut k = 0;
        while k < 16 && pos < out.len() {
            pos += put_word(out, pos, blk[k]);
            k += 1;
        }
    }
    ctr
}

// ---- 编译期已知答案钉板（RFC 8439）----
//
// 期望值全部抄自 RFC 8439 原文：§2.3.2（块函数）、附录 A.1 #1（全零输入——钉 SIGMA）、
// §2.4.2（同一 key 与 nonce 下计数 1、2 两块，连明文与密文）。每条都是 `const` 项：随内核
// 一起求值，零运行时成本，写错一处即编不过。RFC 的向量用 96 位 nonce，占状态字 12..=15；
// 本实现的字 12..=13 是 64 位计数，所以 nonce 的头一个字落在计数的高字上。

/// `a[a0..a0 + n]` 与 `b[b0..b0 + n]` 是否逐字节相同。
const fn spans_equal(a: &[u8], a0: usize, b: &[u8], b0: usize, n: usize) -> bool {
    let mut i = 0;
    while i < n {
        if a[a0 + i] != b[b0 + i] {
            return false;
        }
        i += 1;
    }
    true
}

/// `w` 的前 `n` 个小端字节是否依次等于 `b[b0..b0 + n]`（RFC 8439 §2.3：状态按
/// little-endian 序列化后才是密钥流）。
const fn words_eq_bytes(w: &[u32], b: &[u8], b0: usize, n: usize) -> bool {
    let mut i = 0;
    while i < n {
        if w[i / 4].to_le_bytes()[i % 4] != b[b0 + i] {
            return false;
        }
        i += 1;
    }
    true
}

/// 两块 64 字节接成 128 字节的密钥流。
const fn concat64(a: &[u8; 64], b: &[u8; 64]) -> [u8; 128] {
    let mut ks = [0u8; 128];
    let mut i = 0;
    while i < 64 {
        ks[i] = a[i];
        ks[64 + i] = b[i];
        i += 1;
    }
    ks
}

/// [`expand`] 的对拍（rekey 块占计数 1）：`N` 字节的输出须与密钥流第 32 字节起的前 `N`
/// 字节逐字节相同——下代主密钥所在的前 32 字节不出；返回的下代主密钥须是计数 1 那块的
/// 前 32 字节；返回的计数须是 `want_ctr`（`N` 不超过 32 时一块都不再用 = 2，越过 32 才按
/// 整块推进）。
const fn expand_matches<const N: usize>(
    key: &[u32; 8],
    nonce: [u32; 2],
    ks: &[u8; 128],
    want_ctr: u64,
) -> bool {
    let mut out = [0xAAu8; N];
    let (next_key, ctr) = expand(&mut out, key, 1, nonce);
    ctr == want_ctr && spans_equal(&out, 0, ks, 32, N) && words_eq_bytes(&next_key, ks, 0, 32)
}

/// RFC 8439 §2.3.2：key = 00..1f，计数 1，nonce = 00 00 00 09 | 00 00 00 4a | 00 00 00 00。
const _: () = {
    const KEY: [u32; 8] = [
        0x0302_0100,
        0x0706_0504,
        0x0b0a_0908,
        0x0f0e_0d0c,
        0x1312_1110,
        0x1716_1514,
        0x1b1a_1918,
        0x1f1e_1d1c,
    ];
    const WANT: [u8; 64] = [
        0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20, 0x71,
        0xc4, 0xc7, 0xd1, 0xf4, 0xc7, 0x33, 0xc0, 0x68, 0x03, 0x04, 0x22, 0xaa, 0x9a, 0xc3, 0xd4,
        0x6c, 0x4e, 0xd2, 0x82, 0x64, 0x46, 0x07, 0x9f, 0xaa, 0x09, 0x14, 0xc2, 0xd7, 0x05, 0xd9,
        0x8b, 0x02, 0xa2, 0xb5, 0x12, 0x9c, 0xd1, 0xde, 0x16, 0x4e, 0xb9, 0xcb, 0xd0, 0x83, 0xe8,
        0xa2, 0x50, 0x3c, 0x4e,
    ];
    let blk = chacha20_block(&KEY, 0x0900_0000_0000_0001, [0x4a00_0000, 0]);
    assert!(
        words_eq_bytes(&blk, &WANT, 0, 64),
        "cprng: ChaCha20 块函数不过 RFC 8439 §2.3.2 的向量"
    );
    // 下代主密钥取这块的前 32 字节。
    assert!(
        words_eq_bytes(&next_key_of(&blk), &WANT, 0, 32),
        "cprng: 下代主密钥须取 rekey 块的前 32 字节"
    );
};

/// RFC 8439 附录 A.1 #1：全零 key、全零 nonce、计数 0——钉 SIGMA 四个常量，也钉「计数 0 是
/// 合法块」。
const _: () = {
    const WANT: [u8; 64] = [
        0x76, 0xb8, 0xe0, 0xad, 0xa0, 0xf1, 0x3d, 0x90, 0x40, 0x5d, 0x6a, 0xe5, 0x53, 0x86, 0xbd,
        0x28, 0xbd, 0xd2, 0x19, 0xb8, 0xa0, 0x8d, 0xed, 0x1a, 0xa8, 0x36, 0xef, 0xcc, 0x8b, 0x77,
        0x0d, 0xc7, 0xda, 0x41, 0x59, 0x7c, 0x51, 0x57, 0x48, 0x8d, 0x77, 0x24, 0xe0, 0x3f, 0xb8,
        0xd8, 0x4a, 0x37, 0x6a, 0x43, 0xb8, 0xf4, 0x15, 0x18, 0xa1, 0x1c, 0xc3, 0x87, 0xb6, 0x69,
        0xb2, 0xee, 0x65, 0x86,
    ];
    let blk = chacha20_block(&[0u32; 8], 0, [0, 0]);
    assert!(
        words_eq_bytes(&blk, &WANT, 0, 64),
        "cprng: ChaCha20 块函数不过 RFC 8439 附录 A.1 #1 的向量"
    );
};

/// RFC 8439 §2.4.2：key 同 §2.3.2，nonce = 00 00 00 00 | 00 00 00 4a | 00 00 00 00，计数 1、2
/// 两块，连明文与密文（原文自洽：密钥流 ^ 明文 = 密文）；再拿这两块钉抽取的纯核心。
const _: () = {
    const KEY: [u32; 8] = [
        0x0302_0100,
        0x0706_0504,
        0x0b0a_0908,
        0x0f0e_0d0c,
        0x1312_1110,
        0x1716_1514,
        0x1b1a_1918,
        0x1f1e_1d1c,
    ];
    const NONCE: [u32; 2] = [0x4a00_0000, 0];
    const BLOCK1: [u8; 64] = [
        0x22, 0x4f, 0x51, 0xf3, 0x40, 0x1b, 0xd9, 0xe1, 0x2f, 0xde, 0x27, 0x6f, 0xb8, 0x63, 0x1d,
        0xed, 0x8c, 0x13, 0x1f, 0x82, 0x3d, 0x2c, 0x06, 0xe2, 0x7e, 0x4f, 0xca, 0xec, 0x9e, 0xf3,
        0xcf, 0x78, 0x8a, 0x3b, 0x0a, 0xa3, 0x72, 0x60, 0x0a, 0x92, 0xb5, 0x79, 0x74, 0xcd, 0xed,
        0x2b, 0x93, 0x34, 0x79, 0x4c, 0xba, 0x40, 0xc6, 0x3e, 0x34, 0xcd, 0xea, 0x21, 0x2c, 0x4c,
        0xf0, 0x7d, 0x41, 0xb7,
    ];
    const BLOCK2: [u8; 64] = [
        0x69, 0xa6, 0x74, 0x9f, 0x3f, 0x63, 0x0f, 0x41, 0x22, 0xca, 0xfe, 0x28, 0xec, 0x4d, 0xc4,
        0x7e, 0x26, 0xd4, 0x34, 0x6d, 0x70, 0xb9, 0x8c, 0x73, 0xf3, 0xe9, 0xc5, 0x3a, 0xc4, 0x0c,
        0x59, 0x45, 0x39, 0x8b, 0x6e, 0xda, 0x1a, 0x83, 0x2c, 0x89, 0xc1, 0x67, 0xea, 0xcd, 0x90,
        0x1d, 0x7e, 0x2b, 0xf3, 0x63, 0x74, 0x03, 0x73, 0x20, 0x1a, 0xa1, 0x88, 0xfb, 0xbc, 0xe8,
        0x39, 0x91, 0xc4, 0xed,
    ];
    const PLAIN: [u8; 114] = [
        0x4c, 0x61, 0x64, 0x69, 0x65, 0x73, 0x20, 0x61, 0x6e, 0x64, 0x20, 0x47, 0x65, 0x6e, 0x74,
        0x6c, 0x65, 0x6d, 0x65, 0x6e, 0x20, 0x6f, 0x66, 0x20, 0x74, 0x68, 0x65, 0x20, 0x63, 0x6c,
        0x61, 0x73, 0x73, 0x20, 0x6f, 0x66, 0x20, 0x27, 0x39, 0x39, 0x3a, 0x20, 0x49, 0x66, 0x20,
        0x49, 0x20, 0x63, 0x6f, 0x75, 0x6c, 0x64, 0x20, 0x6f, 0x66, 0x66, 0x65, 0x72, 0x20, 0x79,
        0x6f, 0x75, 0x20, 0x6f, 0x6e, 0x6c, 0x79, 0x20, 0x6f, 0x6e, 0x65, 0x20, 0x74, 0x69, 0x70,
        0x20, 0x66, 0x6f, 0x72, 0x20, 0x74, 0x68, 0x65, 0x20, 0x66, 0x75, 0x74, 0x75, 0x72, 0x65,
        0x2c, 0x20, 0x73, 0x75, 0x6e, 0x73, 0x63, 0x72, 0x65, 0x65, 0x6e, 0x20, 0x77, 0x6f, 0x75,
        0x6c, 0x64, 0x20, 0x62, 0x65, 0x20, 0x69, 0x74, 0x2e,
    ];
    const CIPHER: [u8; 114] = [
        0x6e, 0x2e, 0x35, 0x9a, 0x25, 0x68, 0xf9, 0x80, 0x41, 0xba, 0x07, 0x28, 0xdd, 0x0d, 0x69,
        0x81, 0xe9, 0x7e, 0x7a, 0xec, 0x1d, 0x43, 0x60, 0xc2, 0x0a, 0x27, 0xaf, 0xcc, 0xfd, 0x9f,
        0xae, 0x0b, 0xf9, 0x1b, 0x65, 0xc5, 0x52, 0x47, 0x33, 0xab, 0x8f, 0x59, 0x3d, 0xab, 0xcd,
        0x62, 0xb3, 0x57, 0x16, 0x39, 0xd6, 0x24, 0xe6, 0x51, 0x52, 0xab, 0x8f, 0x53, 0x0c, 0x35,
        0x9f, 0x08, 0x61, 0xd8, 0x07, 0xca, 0x0d, 0xbf, 0x50, 0x0d, 0x6a, 0x61, 0x56, 0xa3, 0x8e,
        0x08, 0x8a, 0x22, 0xb6, 0x5e, 0x52, 0xbc, 0x51, 0x4d, 0x16, 0xcc, 0xf8, 0x06, 0x81, 0x8c,
        0xe9, 0x1a, 0xb7, 0x79, 0x37, 0x36, 0x5a, 0xf9, 0x0b, 0xbf, 0x74, 0xa3, 0x5b, 0xe6, 0xb4,
        0x0b, 0x8e, 0xed, 0xf2, 0x78, 0x5e, 0x42, 0x87, 0x4d,
    ];
    let b1 = chacha20_block(&KEY, 1, NONCE);
    let b2 = chacha20_block(&KEY, 2, NONCE);
    assert!(
        words_eq_bytes(&b1, &BLOCK1, 0, 64),
        "cprng: ChaCha20 块函数不过 RFC 8439 §2.4.2 计数 1 的那一块"
    );
    assert!(
        words_eq_bytes(&b2, &BLOCK2, 0, 64),
        "cprng: ChaCha20 块函数不过 RFC 8439 §2.4.2 计数 2 的那一块"
    );
    const KS: [u8; 128] = concat64(&BLOCK1, &BLOCK2);
    let mut i = 0;
    while i < PLAIN.len() {
        assert!(
            (KS[i] ^ PLAIN[i]) == CIPHER[i],
            "cprng: RFC 8439 §2.4.2 的密钥流 ^ 明文 须等于密文（向量抄错了）"
        );
        i += 1;
    }
    // 抽取的纯核心：下代主密钥所在的前 32 字节不出；从第 32 字节起，写满即停；计数只按真用掉的块推进。
    assert!(
        expand_matches::<1>(&KEY, NONCE, &KS, 2),
        "cprng: 抽取纯核心 1 字节不合"
    );
    assert!(
        expand_matches::<4>(&KEY, NONCE, &KS, 2),
        "cprng: 抽取纯核心 4 字节不合"
    );
    assert!(
        expand_matches::<5>(&KEY, NONCE, &KS, 2),
        "cprng: 抽取纯核心 5 字节不合"
    );
    assert!(
        expand_matches::<31>(&KEY, NONCE, &KS, 2),
        "cprng: 抽取纯核心 31 字节不合"
    );
    assert!(
        expand_matches::<32>(&KEY, NONCE, &KS, 2),
        "cprng: 抽取纯核心 32 字节不合"
    );
    assert!(
        expand_matches::<33>(&KEY, NONCE, &KS, 3),
        "cprng: 抽取纯核心 33 字节不合"
    );
    assert!(
        expand_matches::<64>(&KEY, NONCE, &KS, 3),
        "cprng: 抽取纯核心 64 字节不合"
    );
    assert!(
        expand_matches::<65>(&KEY, NONCE, &KS, 3),
        "cprng: 抽取纯核心 65 字节不合"
    );
    assert!(
        expand_matches::<96>(&KEY, NONCE, &KS, 3),
        "cprng: 抽取纯核心 96 字节不合"
    );
};
