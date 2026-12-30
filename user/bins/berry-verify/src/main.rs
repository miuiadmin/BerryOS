//! P3 案 c 最小形态——装载期验签**助手进程** berry-verify（rootfs
//! `bin/berry-verify` ELF）。ADR #77；设计母法 = `docs/设备侧验签与账本
//! 落盘设计-v1.0.md` §1.3（装载期执法点）/§1.3.3（验签序）；尺寸墙终裁
//! = research/厂商定制化深研/34 号 §98-2（svcmgr 余量恰 1 页 vs
//! berry-crypto 链入 +1772B 结构性不可行 → 案 c：守卫段驻 svcmgr 只出
//! spawn/wait 面，验签本体独立进程、各享 USER_CODE_MAX 128KiB 帽）。
//!
//! ## 调用合同（与 svcmgr `p3_sig_guard` 成对——改参数面须双侧同改）
//!
//! - 拉起 = `berry_exec::spawn_rootfs_elf`（hello 同链）；数据面 = env 块
//!   **gift[4] = rootfs VMO READ dup**（VMO 传数据的最小侵入形：bap/
//!   .sig/pk 全在 rootfs、零拷贝、svcmgr 不产第二数据面）+ argv 五个
//!   **hex8 定宽**几何：`<bap_off> <bap_len> <sig_off> <sig_len> <pk_off>`
//!   （argv_blob 192B 内恰容：argv0 16B + 5×9B = 61B）。
//! - `etc/trust-pk`（rootfs 32B raw 公钥）= 可信锚。**v1 测试场景件**——
//!   正式形 = 设计 §1.4 bootseed `etc/trust-ledger.toml`（账本 TOML 解析
//!   + 水位/TOFU 随 P3 完整策略刀，本件不预坐）。
//! - 语义：`admit::verify_signed` 验签序五步（lib 单源——P3-0 上移件）
//!   → **exit 0 = 过 / 1 = 拒（验签负）/ 2 = 用法·IO 面**（几何坏/读败/
//!   manifest 缺 [security]）。裁决不在此——dev 档 v1 失败 = 降级 + eco
//!   loud 不拒载（§1.3.2 表 dev 行，svcmgr 侧执法；product-locked 拒载
//!   随策略档刀）。
//!
//! ## 零双解析器纪律
//!
//! - manifest 语义单源 = berry-manifest（本 crate 零第二份 manifest 判断）；
//! - .bap 内层 cpio(newc) 步进单源 = berry-loader `cpio_step`（svcmgr
//!   `bap_scan` 同链——雷册 §A139 消费者清单纪律）；
//! - manifest 关键域字节（BSIG-MF 覆盖域）= berry-sign `key_fields_bytes`
//!   （main.rs）的**设备侧镜像**——派生点按设计归调用方 bin（admit.rs
//!   头注「manifest 语义不进 lib」），两处同改义务互指；漂移由
//!   sign→verify E2E 咬（berry-sign 产 .sig 本件验不过即拒——QEMU 真签
//!   场景 = 该对账的运行期执法）。
//!
//! 测试钥纪律：host 单测钥 = RFC 8032 §7.1 公开测试向量（永不真签——
//! 真签面 = 平台签发随 #77/P3）。
//!
//! host target（aarch64-apple-darwin）只编单测（`cargo test -p
//! berry-verify --target <host>`——justfile test-host 挂行随主会话收口，
//! berry-crypto 同款先例）；none target = 设备本体（std 门控手法 =
//! berry-crypto main.rs 同款）。
//! 尺寸终裁(主会话 2026-11-11):红线 10KB→32KB 重钉,现役 26729B 接受——128KiB 帽内余量 4 倍;瘦解析面(破文件域)另刀再议。

// none target（user workspace 默认 target）下 no_std/no_main；host 侧
// （单测）放开 std——实现体对两 target 同源（读面经 trait 抽象）。
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]
// none 空壳无入口符号警告豁免——本件 none 下有真 _start，host 测试构建
// 由 test harness 供 main（ berry-crypto main.rs 同款手法）。
#![cfg_attr(target_os = "none", allow(linker_messages))]

#[cfg(all(target_arch = "x86_64", target_env = "musl", feature = "x86-guest"))]
mod x86_guest;

use berry_crypto::admit::verify_signed;
use berry_crypto::envelope::{ENVELOPE_MAX, PK_LEN};
use berry_crypto::ledger::{Anchor, AnchorType};
use berry_crypto::sha256::Sha256;
use berry_crypto::sha512::{digest256, Sha512};
use berry_manifest::{BAP_MAX, MANIFEST_MAX};

// ---- 共通纯面（argv 解析 + 关键域派生 + 验签链——host 单测同源盖） ----

/// argv 定宽 hex8 解析（svcmgr `sigproto::hex8_encode` 产侧镜像——双侧
/// 金向量钉板：本文件 `tests::WIRE_GOLDEN` 与 svcmgr `sigproto` 的 GOLDEN
/// 同表，unilateral 编码漂移在改侧即红）。wire = 8 个小写 hex（32 位
/// 偏移、最高位在前）；len≠8/大写/非 hex 一律拒。
fn hex8(s: &[u8]) -> Option<u64> {
    if s.len() != 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in s {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => return None,
        };
        v = (v << 4) | d as u64;
    }
    Some(v)
}

/// 装载面几何（argv[1..=5]——见模块头调用合同）。
struct Geom {
    bap_off: u64,
    bap_len: u64,
    sig_off: u64,
    sig_len: u64,
    pk_off: u64,
}

/// env 块 argv blob → 几何。argv0（cpio 名）跳过；恰 5×8 hex，多 token
/// 容忍（产侧单调截断契约下不出现，防御面不拒）。
fn parse_argv(blob: &[u8]) -> Option<Geom> {
    let mut it = blob.split(|&b| b == 0);
    it.next()?; // argv0
    Some(Geom {
        bap_off: hex8(it.next()?)?,
        bap_len: hex8(it.next()?)?,
        sig_off: hex8(it.next()?)?,
        sig_len: hex8(it.next()?)?,
        pk_off: hex8(it.next()?)?,
    })
}

/// 读面抽象：none = rootfs VMO gift（`berry_vmo_read`）；host 测试 =
/// 内存镜像。验签链对读面单源（syscall 面不进纯逻辑）。
trait Face {
    /// 读 [off, off+buf.len()) 进 buf；false = 读败（越界/IO）。
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> bool;
}

/// u8 长度前缀字符串追加（berry-sign `push_lstr` 镜像——同改义务见
/// 模块头）。
fn push_lstr(out: &mut [u8], n: &mut usize, s: &[u8]) -> Option<()> {
    if s.len() > 255 || out.len() < *n + 1 + s.len() {
        return None;
    }
    out[*n] = s.len() as u8;
    out[*n + 1..*n + 1 + s.len()].copy_from_slice(s);
    *n += 1 + s.len();
    Some(())
}

/// u16 十进制**变宽**发射（无前导零——`format!("{{}}")` Display 同文法）。
fn push_u16_dec(out: &mut [u8], n: &mut usize, v: u16) -> Option<()> {
    let mut b = [0u8; 5]; // u16 ≤ 65535 → ≤5 位
    let mut i = b.len();
    let mut x = v;
    loop {
        i -= 1;
        b[i] = b'0' + (x % 10) as u8;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    if out.len() < *n + (b.len() - i) {
        return None;
    }
    out[*n..*n + (b.len() - i)].copy_from_slice(&b[i..]);
    *n += b.len() - i;
    Some(())
}

/// SdkVer → `maj.min.pat`（**变宽 + 点分隔**——berry-sign `ver_str` 的
/// no-fmt 镜像；漏点/定宽都会漂关键域字节 = 验签必拒，勿改。首轮 E2E
/// 实咬教训：唯 [compat] 在场的件（APPDEMO）拒、其余 8 件过——漏点
/// 只影响带版本串的件）。
fn push_ver(out: &mut [u8], n: &mut usize, v: &berry_manifest::SdkVer) -> Option<()> {    push_u16_dec(out, n, v.major)?;
    if out.len() < *n + 1 {
        return None;
    }
    out[*n] = b'.';
    *n += 1;
    push_u16_dec(out, n, v.minor)?;
    if out.len() < *n + 1 {
        return None;
    }
    out[*n] = b'.';
    *n += 1;
    push_u16_dec(out, n, v.patch)
}

/// manifest 关键域字节：`"BSIG-MF"` ‖ L‖id ‖ L‖version ‖ compat 标志
/// （0x00 缺席 / 0x01 在场‖L‖min‖L‖target‖L‖compile）‖ L‖profile ‖
/// L‖key_lineage ‖ L‖integrator——**berry-sign `key_fields_bytes`
/// （main.rs）的设备侧镜像**（24 号 §3.4-②；同改义务互指，模块头）。
/// 无 [security] = None（调用方按拒处理——空 lineage 恒回声拒同义）。
fn key_fields(m: &berry_manifest::Manifest, out: &mut [u8]) -> Option<usize> {
    let sec = m.security?;
    if out.len() < 7 {
        return None;
    }
    out[..7].copy_from_slice(b"BSIG-MF");
    let mut n = 7usize;
    push_lstr(out, &mut n, m.id.as_bytes())?;
    push_lstr(out, &mut n, m.version.as_bytes())?;
    match &m.compat {
        None => {
            if out.len() < n + 1 {
                return None;
            }
            out[n] = 0x00;
            n += 1;
        }
        Some(c) => {
            if out.len() < n + 1 {
                return None;
            }
            out[n] = 0x01;
            n += 1;
            for v in [&c.min, &c.target, &c.compile] {
                // 每版本串也是 lstr（berry-sign `push_lstr(ver_str(v))`
                // 镜像——向量钉板 key_fields_vec 执法：长度前缀不可缺）。
                let mut vb = [0u8; 17]; // "65535.65535.65535" 上界
                let mut vn = 0usize;
                push_ver(&mut vb, &mut vn, v)?;
                push_lstr(out, &mut n, &vb[..vn])?;
            }
        }
    }
    push_lstr(out, &mut n, sec.profile.as_bytes())?;
    push_lstr(out, &mut n, sec.key_lineage.as_bytes())?;
    push_lstr(out, &mut n, sec.integrator.as_bytes())?;
    Some(n)
}

/// 验签主链（几何 → pk 锚 → .sig → bap 全字节流式摘要 + manifest 走查
/// → 关键域摘要 → `admit::verify_signed` 五步序）。返回 false = 拒
/// （拒因分族归 lib Reason，本件出口码不细分——dev 档 v1 词面统一
/// `sig bad`，诊断细分随策略档刀）。
fn verify_chain(face: &mut dyn Face, g: &Geom) -> bool {
    // 几何越域（用法面）。末项：bap 的最后一个字节必须落在 u64 之内——bap 摆在
    // 顶部、bap_len 声明到 2^64 之外时，流式摘要的窗位置会回绕到低位去读别的
    // 字节（debug 下是加法溢出 panic）；两遍流式走查与 manifest 载荷读的全部
    // 偏移都在 [bap_off, bap_off + bap_len) 之内，这一道门一并盖住。
    if g.bap_len == 0
        || g.bap_len > BAP_MAX as u64
        || g.sig_len == 0
        || g.sig_len as usize > ENVELOPE_MAX
        || g.bap_off.checked_add(g.bap_len - 1).is_none()
    {
        return false;
    }
    let mut pk = [0u8; PK_LEN];
    if !face.read_at(g.pk_off, &mut pk) {
        return false;
    }
    let mut sig = [0u8; ENVELOPE_MAX];
    if !face.read_at(g.sig_off, &mut sig[..g.sig_len as usize]) {
        return false;
    }
    // bap 全字节摘要：流式 1KiB 窗（BAP_MAX 4MiB 不整档驻留——设计
    // §1.3.1「装载期二次流式读」）。两遍走查（摘要线性一遍 + manifest
    // 步进一遍）防「跳跃步进漏摘要数据字节」面（cpio_step 的 next_off
    // 跳过数据区——单遍合流会漏 digested 区间）。
    let mut chunk = [0u8; 1024];
    let mut h = Sha512::new_256();
    let mut pos = 0u64;
    while pos < g.bap_len {
        let want = ((g.bap_len - pos).min(chunk.len() as u64)) as usize;
        if !face.read_at(g.bap_off + pos, &mut chunk[..want]) {
            return false;
        }
        h.update(&chunk[..want]);
        pos += want as u64;
    }
    let mut full = [0u8; 64];
    h.finalize(&mut full);
    let mut bd = [0u8; 32];
    bd.copy_from_slice(&full[..32]);
    // manifest 走查（cpio_step 单源——svcmgr bap_scan 同链，只找
    // manifest.toml；重复/超帽 = 拒，bap_scan「bap shape」同义）。
    let mut mf = [0u8; MANIFEST_MAX];
    let mut mf_len = 0usize;
    let mut got = false;
    let mut sums_buf = [0u8; 2048];
    let mut sums_len = 0usize;
    let mut got_sums = false;
    let mut pos = 0u64;
    while pos < g.bap_len {
        let want = ((g.bap_len - pos).min(chunk.len() as u64)) as usize;
        if !face.read_at(g.bap_off + pos, &mut chunk[..want]) {
            return false;
        }
        match berry_loader::cpio_step(&chunk[..want], pos, g.bap_len) {
            Ok(berry_loader::StepOutcome::End) => break,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                if s.name == "manifest.toml" {
                    if got || s.data_len as usize > mf.len() {
                        return false;
                    }
                    if !face.read_at(g.bap_off + s.data_off, &mut mf[..s.data_len as usize]) {
                        return false;
                    }
                    mf_len = s.data_len as usize;
                    got = true;
                } else if s.name == "SHA256SUMS" {
                    if got_sums || s.data_len as usize > sums_buf.len() {
                        return false;
                    }
                    if !face.read_at(g.bap_off + s.data_off, &mut sums_buf[..s.data_len as usize]) {
                        return false;
                    }
                    sums_len = s.data_len as usize;
                    got_sums = true;
                }
                pos = s.next_off;
            }
            Err(_) => return false,
        }
    }
    if !got {
        return false;
    }
    if got_sums && !verify_sums_in_bap(face, g.bap_off, g.bap_len, &sums_buf[..sums_len]) {
        return false;
    }
    let Ok(man) = berry_manifest::parse(&mf[..mf_len]) else {
        return false;
    };
    let Some(sec) = man.security else {
        return false; // 无 [security]：无 lineage 可回声对账（恒拒面）
    };
    let mut kf = [0u8; 192]; // ≤ 7+2×25+1+3×13+3×17 ≈ 130B（值域执法下）
    let Some(kn) = key_fields(&man, &mut kf) else {
        return false;
    };
    let md = digest256(&kf[..kn]);
    let anchors = [Anchor { pk, ty: AnchorType::System }];
    verify_signed(&anchors, sec.key_lineage.as_bytes(), &bd, &md, &sig[..g.sig_len as usize]).is_ok()
}

/// 逐字节核对 `.bap` 内 `SHA256SUMS` 与实际 cpio 条目载荷（零堆分配、流式 512B 窗）。
/// 格式：`"<64 lowercase hex>  <entry_name>\n"`（`mkapp` 与 GNU `sha256sum` 同形）。
fn verify_sums_in_bap<F: Face + ?Sized>(face: &mut F, bap_off: u64, bap_len: u64, sums: &[u8]) -> bool {
    const MAX_SUM_ENTRIES: usize = 24;
    const MAX_NAME: usize = 64;
    let mut names = [[0u8; MAX_NAME]; MAX_SUM_ENTRIES];
    let mut name_lens = [0usize; MAX_SUM_ENTRIES];
    let mut expected = [[0u8; 32]; MAX_SUM_ENTRIES];
    let mut seen = [false; MAX_SUM_ENTRIES];
    let mut count = 0usize;

    let mut start = 0usize;
    while start < sums.len() {
        let end = sums[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(sums.len(), |p| start + p);
        let line = &sums[start..end];
        start = end + 1;
        if line.is_empty() {
            continue;
        }
        // 至少 64 hex + "  " + 1B name
        if line.len() < 67 || &line[64..66] != b"  " {
            return false;
        }
        let mut dig = [0u8; 32];
        for i in 0..32 {
            let Some(hi) = hex_nibble_lower(line[i * 2]) else {
                return false;
            };
            let Some(lo) = hex_nibble_lower(line[i * 2 + 1]) else {
                return false;
            };
            dig[i] = (hi << 4) | lo;
        }
        let nm = &line[66..];
        if nm.is_empty() || nm.len() > MAX_NAME || nm == b"SHA256SUMS" {
            return false;
        }
        if (0..count).any(|k| &names[k][..name_lens[k]] == nm) {
            return false; // 重复条目拒收
        }
        if count >= MAX_SUM_ENTRIES {
            return false;
        }
        names[count][..nm.len()].copy_from_slice(nm);
        name_lens[count] = nm.len();
        expected[count] = dig;
        count += 1;
    }
    if count == 0 {
        return false;
    }

    let mut hdr_chunk = [0u8; 512];
    let mut data_chunk = [0u8; 512];
    let mut pos = 0u64;
    while pos < bap_len {
        let want = ((bap_len - pos).min(hdr_chunk.len() as u64)) as usize;
        if !face.read_at(bap_off + pos, &mut hdr_chunk[..want]) {
            return false;
        }
        match berry_loader::cpio_step(&hdr_chunk[..want], pos, bap_len) {
            Ok(berry_loader::StepOutcome::End) => break,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                if s.name != "SHA256SUMS" {
                    let Some(idx) = (0..count).find(|&k| &names[k][..name_lens[k]] == s.name.as_bytes()) else {
                        return false; // 包内存在未纳入 SHA256SUMS 覆盖的条目
                    };
                    if seen[idx] {
                        return false;
                    }
                    let mut h = Sha256::new();
                    let mut rem = s.data_len;
                    let mut off = g_add(bap_off, s.data_off);
                    while rem > 0 {
                        let take = (rem.min(data_chunk.len() as u64)) as usize;
                        if !face.read_at(off, &mut data_chunk[..take]) {
                            return false;
                        }
                        h.update(&data_chunk[..take]);
                        off += take as u64;
                        rem -= take as u64;
                    }
                    if h.finalize() != expected[idx] {
                        return false;
                    }
                    seen[idx] = true;
                }
                pos = s.next_off;
            }
            Err(_) => return false,
        }
    }
    seen[..count].iter().all(|&v| v)
}

#[inline]
fn g_add(a: u64, b: u64) -> u64 {
    a.saturating_add(b)
}

#[inline]
fn hex_nibble_lower(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

// ---- 设备本体（none target）：env 块收面 + rootfs 读面 ----

#[cfg(target_os = "none")]
mod dev {
    use super::{parse_argv, verify_chain, Face};
    use berry_sys::{berry_channel_recv, berry_process_exit, berry_vmo_read, Handle};

    /// rootfs VMO 读面（env gift[4]——守卫 dup 的 READ 别名）。
    struct Rootfs(Handle);

    impl Face for Rootfs {
        fn read_at(&mut self, off: u64, buf: &mut [u8]) -> bool {
            berry_vmo_read(self.0, buf.as_mut_ptr(), off, buf.len()) == 0
        }
    }

    /// 入口 x0 = env 通道端（d-3a processargs v1——hello 同链）。gift 布局
    /// = spawn_rootfs_elf 契约前缀 [stdout, stdin(dummy feeder 端),
    /// self_proc, self_vmar, extras…]——extras[0]（= gift[4]）= rootfs
    /// dup。收窗容量 8 ≥ 5（chan 随行帽 6 + 富余——collect_eof 同口径）。
    #[link_section = ".text.entry"]
    #[no_mangle]
    pub extern "C" fn _start(env: Handle) -> ! {
        let mut blob = [0u8; 192];
        let mut nb = blob.len();
        let mut hs = [0 as Handle; 8];
        let mut nh = hs.len();
        if berry_channel_recv(env, blob.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh) != 0
            || nh < 5
        {
            berry_process_exit(2); // env 块坏/缺 rootfs gift（用法面）
        }
        let Some(g) = parse_argv(&blob[..nb]) else {
            berry_process_exit(2);
        };
        let mut face = Rootfs(hs[4]);
        if verify_chain(&mut face, &g) {
            berry_process_exit(0);
        }
        berry_process_exit(1);
    }
}

// none 面的 no_std 义务（宿主实编不携）。
#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

// x86 客机桌面层验签面：通过既有 x86 FAT16 BLK_RW 读 DESKTOP.BAP、
// DESKTOP.SIG、DESKMAN.JSN；实现体在 x86_guest 模块，复用 berry-loader
// CPIO、berry-crypto SHA-256 与 berry-pkgtx proof 常量合同。
#[cfg(all(target_arch = "x86_64", target_env = "musl", feature = "x86-guest"))]
fn main() -> ! {
    x86_guest::main()
}

// 宿主误跑面（真宿主出口 = 单测 harness，不走此 main）。
#[cfg(not(any(
    target_os = "none",
    all(target_arch = "x86_64", target_env = "musl", feature = "x86-guest")
)))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "berry-verify: 设备侧验签助手（rootfs ELF）——宿主面仅单测：cargo test -p berry-verify --target <host>"
    );
    std::process::ExitCode::from(2)
}

// ---- host 单测（argv 解析 + 验签链纯函数面；测试钥 = RFC 8032 公开向量）----

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8032 §7.1 TEST 1 官方密钥（公开测试向量——永不真签）。
    const SK_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const PK_HEX: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    fn unhex32(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    // ---- 协议锁：wire 金向量（与 svcmgr::sigproto GOLDEN 同表——双侧同改；
    //  unilateral 编码漂移在本侧即红） ----

    /// wire 金向量：消费侧（截断形态的高 32 位消费侧永不收到——值域钳
    /// 0xffffffff 内）。产侧表含 (0x1_0000_0002, "00000002") 截断腿。
    const WIRE_GOLDEN: &[(u64, &[u8; 8])] = &[
        (0x0000_0000, b"00000000"),
        (0x0000_0001, b"00000001"),
        (0x0000_000a, b"0000000a"),
        (0x0000_00ff, b"000000ff"),
        (0x1234_5678, b"12345678"),
        (0xdead_beef, b"deadbeef"),
        (0xffff_ffff, b"ffffffff"),
        (0x0000_0002, b"00000002"),
    ];

    #[test]
    fn wire_hex8_golden_decode() {
        for (v, s) in WIRE_GOLDEN {
            assert_eq!(hex8(s.as_slice()), Some(*v), "decode {s:?}");
        }
    }

    #[test]
    fn wire_hex8_rejects_non_canonical() {
        assert_eq!(hex8(b""), None);
        assert_eq!(hex8(b"1234567"), None); // 短
        assert_eq!(hex8(b"123456789"), None); // 长
        assert_eq!(hex8(b"DEADBEEF"), None); // 大写拒（产侧恒小写）
        assert_eq!(hex8(b"1234567g"), None); // 非 hex
        assert_eq!(hex8(b"deadbee "), None); // 空格混入
    }

    // ---- argv 解析 ----

    fn blob_for(geom: &[u64; 5]) -> Vec<u8> {
        let mut b = b"bin/berry-verify\0".to_vec();
        for g in geom {
            b.extend_from_slice(format!("{g:08x}").as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn argv_pos() {
        let g = parse_argv(&blob_for(&[0x11, 0x40000, 0xdeadbeef, 120, 0x20])).unwrap();
        assert_eq!((g.bap_off, g.bap_len, g.sig_off, g.sig_len, g.pk_off),
            (0x11, 0x40000, 0xdeadbeef, 120, 0x20));
    }

    /// 关键域字节向量钉板（**点分隔回归锚**——首轮 E2E 实咬：push_ver 漏
    /// 点 → 唯 [compat] 件拒；此向量 = berry-sign `key_fields_bytes` 对
    /// 同 manifest 的逐字节镜像，漂即红）。
    #[test]
    fn key_fields_vec() {
        let m = berry_manifest::parse(MF).unwrap();
        let mut kf = [0u8; 192];
        let n = key_fields(&m, &mut kf).unwrap();
        // 期望 = "BSIG-MF" ‖L‖id ‖L‖ver ‖01 ‖L‖0.1.0×3 ‖L‖profile ‖L‖lineage ‖L‖integrator
        let mut want = Vec::new();
        want.extend_from_slice(b"BSIG-MF");
        for part in [
            m.id.as_bytes(),
            m.version.as_bytes(),
            &[0x01u8][..],
            b"0.1.0",
            b"0.1.0",
            b"0.1.0",
            b"ed25519-main",
            b"p3-verify",
            b"berryos-dev",
        ] {
            if part.len() == 1 && part[0] == 0x01 {
                want.push(0x01); // compat 标志位非 lstr
            } else {
                want.push(part.len() as u8);
                want.extend_from_slice(part);
            }
        }
        assert_eq!(&kf[..n], &want[..], "关键域字节镜像漂移（点分隔/长度前缀）");
    }

    #[test]
    fn argv_neg() {
        // 缺项（4 token）：完整 blob 产线裁尾。
        let mut b = b"bin/berry-verify\0".to_vec();
        for g in &[1u64, 2, 3, 4] {
            b.extend_from_slice(format!("{g:08x}").as_bytes());
            b.push(0);
        }
        assert!(parse_argv(&b).is_none());
        let mut b = b"bin/berry-verify\0abc\0".to_vec();
        assert!(parse_argv(&b).is_none());
        b = b"bin/berry-verify\0ABCDEF01\0".to_vec();
        assert!(parse_argv(&b).is_none());
        b = b"bin/berry-verify\0zzzzzzzz\0".to_vec();
        assert!(parse_argv(&b).is_none());
        assert!(parse_argv(b"\0").is_none());
    }

    /// hex8 逐字节穷举、argv 的多 token / 缺 token / 无尾 NUL 三形，以及
    /// 「几何越域在读面之前拒」——读面一被碰就炸，证明拒收发生在任何读之前；
    /// 恰在帽上的两档进了读面（读败即拒）（2026-12-07 车道自主查漏 Wave 3）。
    /// 贴顶的 u64 值（u64::MAX 一类）编不进 8 位 hex，进不了几何面——贴顶偏移
    /// 的行为见 `chain_offsets_near_u64_ceiling`。
    #[test]
    fn hex8_exhaustive_and_geometry_rejects_before_any_read() {
        for len in 0..=10usize {
            assert_eq!(hex8(&vec![b'0'; len]).is_some(), len == 8, "len {len}");
        }
        assert_eq!(hex8(b"0000000a"), Some(10));
        assert_eq!(hex8(b"ffffffff"), Some(u32::MAX as u64));
        assert_eq!(hex8(b"00000000"), Some(0));
        assert_eq!(hex8(b"ffffffff").unwrap() >> 32, 0, "hex8 只出 32 位");
        for at in 0..8 {
            let mut n_ok = 0usize;
            for v in 0..=255u8 {
                let mut s = *b"0000000a";
                s[at] = v;
                match hex8(&s) {
                    None => {}
                    Some(got) => {
                        n_ok += 1;
                        assert!(v.is_ascii_hexdigit() && !v.is_ascii_uppercase(), "偏移 {at} 收下了 0x{v:02x}");
                        // 独立算一遍期望：小写 hex 的位权；基串其余位是 "0000000a"。
                        let d = if v.is_ascii_digit() { v - b'0' } else { v - b'a' + 10 } as u64;
                        let rest = if at == 7 { 0 } else { 10 };
                        assert_eq!(got, (d << (4 * (7 - at) as u64)) | rest);
                    }
                }
            }
            assert_eq!(n_ok, 16, "偏移 {at}：恰 16 个十六进制小写字节收");
        }
        // 多 token 容忍（产侧单调截断契约下不出现）；去尾 NUL 的末 token 照收；
        // 第 5 个 token 缺 = None。
        let mut b = blob_for(&[1, 2, 3, 4, 5]);
        b.extend_from_slice(b"deadbeef\0cafebabe\0");
        let g = parse_argv(&b).unwrap();
        assert_eq!((g.bap_off, g.bap_len, g.sig_off, g.sig_len, g.pk_off), (1, 2, 3, 4, 5));
        let full = blob_for(&[1, 2, 3, 4, 5]);
        let no_nul = &full[..full.len() - 1];
        assert_eq!(parse_argv(no_nul).unwrap().pk_off, 5);
        assert!(parse_argv(&full[..17 + 4 * 9]).is_none(), "第 5 个 token 缺");
        // token 里混进空格 / CR / tab / 大写：定宽 hex 不收（不是 trim 面）。
        for v in [b' ', b'\r', b'\t', b'A', b'x', 0x00, 0xFF] {
            let mut t = *b"0000000a";
            t[3] = v;
            assert!(hex8(&t).is_none(), "0x{v:02x}");
            let mut b = b"bin/berry-verify\0".to_vec();
            b.extend_from_slice(&t);
            assert!(parse_argv(&b).is_none());
        }

        // 几何越域：读面一被碰就炸。
        struct Boom;
        impl Face for Boom {
            fn read_at(&mut self, _: u64, _: &mut [u8]) -> bool {
                panic!("几何越域的件不该读面")
            }
        }
        let good = [1u64, 4096, 0x2000, 200, 0x3000];
        // 几何序 = [bap_off, bap_len, sig_off, sig_len, pk_off]：只动 bap_len 与 sig_len。
        for (i, v) in [
            (1usize, 0u64),
            (1, BAP_MAX as u64 + 1),
            (3, 0),
            (3, ENVELOPE_MAX as u64 + 1),
        ] {
            let mut g = good;
            g[i] = v;
            assert!(!verify_chain(&mut Boom, &parse_argv(&blob_for(&g)).unwrap()), "几何 [{i}] = {v:#x}");
        }
        // 恰在帽上：bap_len = BAP_MAX、sig_len = ENVELOPE_MAX 过了几何门、进到读面。
        struct Blind;
        impl Face for Blind {
            fn read_at(&mut self, _: u64, _: &mut [u8]) -> bool {
                false // 读败
            }
        }
        for g in [
            [1u64, BAP_MAX as u64, 0x2000, 200, 0x3000],
            [1, 4096, 0x2000, ENVELOPE_MAX as u64, 0x3000],
        ] {
            assert!(!verify_chain(&mut Blind, &parse_argv(&blob_for(&g)).unwrap()));
        }
    }

    // ---- 验签链（正/篡改/换锚/截断四件——berry-sign selftest 同族）----

    /// 测试 manifest（[security] 三键 + [compat] 三值——关键域全覆盖）。
    const MF: &[u8] = b"[app]\n\
                    id = \"P3VERIFY\"\n\
                    version = \"0.1.0\"\n\
                    entry = \"bin/p3verify\"\n\
                    type = \"app\"\n\
                    intent = \"utility\"\n\
                    \n[compat]\n\
                    min = \"0.1.0\"\n\
                    target = \"0.1.0\"\n\
                    compile = \"0.1.0\"\n\
                    \n[capabilities]\n\
                    console = true\n\
                    \n[security]\n\
                    profile = \"ed25519-main\"\n\
                    key_lineage = \"p3-verify\"\n\
                    integrator = \"berryos-dev\"\n";

    /// 单条目 manifest.toml cpio(newc) 容器（**测试夹具写侧**——几何 =
    /// 头 110B + 名垫 4096 + 数据垫 4096，berry-sign selftest `cpio_pack`
    /// 同款对拍件；§A139 消费面注记同款）。
    fn cpio_pack(payload: &[u8]) -> Vec<u8> {
        let name = b"manifest.toml\0";
        let mut out = Vec::new();
        out.extend_from_slice(b"070701");
        for i in 0..13 {
            let v = if i == 6 { payload.len() } else if i == 11 { name.len() } else { 0 };
            out.extend_from_slice(format!("{v:08x}").as_bytes());
        }
        out.extend_from_slice(name);
        while out.len() % 4096 != 0 {
            out.push(0);
        }
        out.extend_from_slice(payload);
        while out.len() % 4096 != 0 {
            out.push(0);
        }
        out
    }

    /// 信封构造（berry-sign `sign_envelope` 的测试镜像——关键域/lineage
    /// 经本 crate `key_fields` 单源派生，正样例即镜像对拍）。
    fn sign_envelope(sk: &[u8; 32], bap: &[u8], gen: u32) -> Vec<u8> {
        use berry_crypto::ed25519;
        use berry_crypto::envelope::{
            top_message, ChainNode, SigEnvelopeV1, ALG_ED25519_SHA512_256, CHAIN_NODES_MAX,
            LINEAGE_MAX, SIG_LEN, TOP_MSG_MAX,
        };
        let man = berry_manifest::parse(MF).unwrap();
        let sec = man.security.unwrap();
        let lineage = sec.key_lineage.as_bytes();
        let mut kf = [0u8; 192];
        let kn = key_fields(&man, &mut kf).unwrap();
        let md = digest256(&kf[..kn]);
        let bd = digest256(bap);
        let pk = ed25519::public_key(sk);
        let mut env = SigEnvelopeV1 {
            alg_id: ALG_ED25519_SHA512_256,
            lineage: [0; LINEAGE_MAX],
            lineage_len: lineage.len(),
            gen,
            pk,
            pending: None,
            chain: [ChainNode { new_pk: [0; 32], rot_sig: [0; SIG_LEN] }; CHAIN_NODES_MAX],
            chain_len: 0,
            top_sig: [0; SIG_LEN],
        };
        env.lineage[..lineage.len()].copy_from_slice(lineage);
        let mut buf = [0u8; ENVELOPE_MAX];
        let n = env.encode(&mut buf).unwrap();
        let mut msg = [0u8; TOP_MSG_MAX];
        let mn = top_message(&buf[..n - SIG_LEN], &bd, &md, &mut msg).unwrap();
        env.top_sig = ed25519::sign(sk, &msg[..mn]);
        let n2 = env.encode(&mut buf).unwrap();
        buf[..n2].to_vec()
    }

    /// 内存读面（[bap ‖ sig ‖ pk] 平铺——几何按布局派生）。
    #[derive(Clone)]
    struct Mem(Vec<u8>);

    impl Face for Mem {
        fn read_at(&mut self, off: u64, buf: &mut [u8]) -> bool {
            let o = off as usize;
            match o.checked_add(buf.len()) {
                Some(e) if e <= self.0.len() => {
                    buf.copy_from_slice(&self.0[o..e]);
                    true
                }
                _ => false,
            }
        }
    }

    /// 布景：bap + sig + pk 平铺 → (Mem, Geom)。
    fn stage(bap: &[u8], sig: &[u8], pk: &[u8; 32]) -> (Mem, Geom) {
        let mut m = Vec::new();
        let bap_off = 0u64;
        m.extend_from_slice(bap);
        let sig_off = m.len() as u64;
        m.extend_from_slice(sig);
        let pk_off = m.len() as u64;
        m.extend_from_slice(pk);
        (
            Mem(m),
            Geom {
                bap_off,
                bap_len: bap.len() as u64,
                sig_off,
                sig_len: sig.len() as u64,
                pk_off,
            },
        )
    }

    #[test]
    fn chain_pos() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bap = cpio_pack(MF);
        let sig = sign_envelope(&sk, &bap, 1);
        let (mut face, g) = stage(&bap, &sig, &pk);
        assert!(verify_chain(&mut face, &g), "正样例：签→验链全过（含关键域镜像对拍）");
    }

    #[test]
    fn chain_neg_tamper() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let sig = sign_envelope(&sk, &cpio_pack(MF), 1);
        let mut bap = cpio_pack(MF);
        bap[100] ^= 0x01; // 载荷改一字节（BSIG-TOP 覆盖 bap 全字节摘要）
        let (mut face, g) = stage(&bap, &sig, &pk);
        assert!(!verify_chain(&mut face, &g), "篡改载荷必拒");
    }

    #[test]
    fn chain_neg_wrong_pk() {
        let sk = unhex32(SK_HEX);
        let mut wrong = unhex32(PK_HEX);
        wrong[0] ^= 0x01; // 锚不见证信封钥（KeyMismatch 面）
        let bap = cpio_pack(MF);
        let sig = sign_envelope(&sk, &bap, 1);
        let (mut face, g) = stage(&bap, &sig, &wrong);
        assert!(!verify_chain(&mut face, &g), "换锚必拒");
    }

    #[test]
    fn chain_neg_trunc_sig() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bap = cpio_pack(MF);
        let sig = sign_envelope(&sk, &bap, 1);
        let (mut face, g) = stage(&bap, &sig[..sig.len() - 1], &pk);
        assert!(!verify_chain(&mut face, &g), ".sig 截断必拒（信封 BadLen 单一解释面）");
    }

    #[test]
    fn chain_neg_geom() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bap = cpio_pack(MF);
        let sig = sign_envelope(&sk, &bap, 1);
        // 读面越界（pk_off 越档）与 bap_len 越帽（BAP_MAX）两用法面。
        let (mut face, mut g) = stage(&bap, &sig, &pk);
        g.pk_off = u32::MAX as u64;
        assert!(!verify_chain(&mut face, &g));
        let (mut face, mut g) = stage(&bap, &sig, &pk);
        g.bap_len = BAP_MAX as u64 + 1;
        assert!(!verify_chain(&mut face, &g));
    }

    /// 偏移贴顶（2026-12-07 Wave 3）：同一份已签 bap 摆到 u64 顶部。整份都在
    /// 2^64 之内时验签照过（高位偏移本身不是错）；bap 的最后一个字节探出 2^64
    /// 就在几何门拒——旧实现在这里做流式窗位置的加法，debug 下溢出 panic、
    /// release 下回绕到低位去读别的字节。现行调用链的几何来自 hex8（至多 32 位）
    /// 到不了这里；本用例直接造 `Geom`，钉的是函数对它参数类型的全域。
    #[test]
    fn chain_offsets_near_u64_ceiling() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bap = cpio_pack(MF);
        let sig = sign_envelope(&sk, &bap, 1);
        // 布景：bap 排在最后（它的尾先探顶）。
        let mut m = Vec::new();
        let pk_off = 0u64;
        m.extend_from_slice(&pk);
        let sig_off = m.len() as u64;
        m.extend_from_slice(&sig);
        let bap_off = m.len() as u64;
        m.extend_from_slice(&bap);
        let total = m.len() as u64;
        /// 布景整体抬高 `lift`；读面按合同先核 `[off, off+len)` 落在 u64 之内。
        struct Lifted(Mem, u64);
        impl Face for Lifted {
            fn read_at(&mut self, off: u64, buf: &mut [u8]) -> bool {
                if off.checked_add(buf.len() as u64 - 1).is_none() {
                    return false; // 末字节落在 2^64 之外 = 越界
                }
                match off.checked_sub(self.1) {
                    Some(o) => self.0.read_at(o, buf),
                    None => false,
                }
            }
        }
        // 几何字段是裸 u64：抬高用回绕加法造出「探出 2^64」的件（门与读面负责拒）。
        let geom = |lift: u64| Geom {
            bap_off: bap_off.wrapping_add(lift),
            bap_len: bap.len() as u64,
            sig_off: sig_off.wrapping_add(lift),
            sig_len: sig.len() as u64,
            pk_off: pk_off.wrapping_add(lift),
        };
        // 末档：整份的最后一个字节恰在 u64::MAX。
        for lift in [0u64, 1 << 40, u64::MAX - total + 1] {
            let mut face = Lifted(Mem(m.clone()), lift);
            assert!(verify_chain(&mut face, &geom(lift)), "lift {lift:#x}");
        }
        // 探顶：多一个字节 / 多一个窗 / pk 或 sig 自己就出界。
        for lift in [u64::MAX - total + 2, u64::MAX - total + 1025, u64::MAX - 1, u64::MAX] {
            let mut face = Lifted(Mem(m.clone()), lift);
            assert!(!verify_chain(&mut face, &geom(lift)), "lift {lift:#x}");
        }
    }

    /// 大数据面（设备实测量级）：380KB 级 .bap——流式摘要 372+ 窗 + 跨窗
    /// manifest 走查（QEMU APPDEMO 件同量级；E2E 首轮 APPDEMO 单件异常的
    /// 排除面——大窗跳步/摘要分片在此纯函数面钉板）。
    #[test]
    fn chain_pos_large_bap() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let mut bap = cpio_pack(MF);
        // manifest 条目后垫 ~380KB 填充（cpio_pad 条目：bin/pad 名几何同构）。
        let pad = vec![0xA5u8; 380 * 1024];
        let name = b"bin/pad\0";
        bap.extend_from_slice(b"070701");
        for i in 0..13 {
            let v = if i == 6 { pad.len() } else if i == 11 { name.len() } else { 0 };
            bap.extend_from_slice(format!("{v:08x}").as_bytes());
        }
        bap.extend_from_slice(name);
        while bap.len() % 4096 != 0 {
            bap.push(0);
        }
        bap.extend_from_slice(&pad);
        while bap.len() % 4096 != 0 {
            bap.push(0);
        }
        assert!(bap.len() > 380 * 1024);
        let sig = sign_envelope(&sk, &bap, 1);
        let (mut face, g) = stage(&bap, &sig, &pk);
        assert!(verify_chain(&mut face, &g), "380KB 级流式摘要 + 跨窗走查全过");
    }

    /// 真件 E2E（env 门控——构建树易失面不进默认测试面）：
    /// `BERRY_VERIFY_E2E_DIR=<dir>` 内 `<ID>.bap`/`<ID>.bap.sig`/`trust-pk`
    /// 逐件过链（sign-user 产线对账——QEMU APPDEMO 异常的宿主复现面）。
    #[test]
    fn chain_e2e_real_artifacts() {
        let Ok(dir) = std::env::var("BERRY_VERIFY_E2E_DIR") else {
            return; // 缺席 = 跳过（默认测试面零构建树依赖）
        };
        let pk: [u8; 32] = std::fs::read(format!("{dir}/trust-pk"))
            .expect("E2E: trust-pk 读败")
            .try_into()
            .expect("E2E: trust-pk 非 32B");
        let mut n = 0;
        for ent in std::fs::read_dir(&dir).expect("E2E: 目录读败") {
            let p = ent.unwrap().path();
            let Some(ext) = p.extension() else { continue };
            if ext != "bap" || !p.file_name().unwrap().to_str().unwrap().ends_with(".bap") {
                continue;
            }
            let bap = std::fs::read(&p).unwrap();
            let Ok(sig) = std::fs::read(format!("{}.sig", p.display())) else {
                continue; // selftest 夹具面（APPTOMB 无 [security] 被 sign 正拒——跳过）
            };
            let (mut face, g) = stage(&bap, &sig, &pk);
            assert!(
                verify_chain(&mut face, &g),
                "E2E: {} 验签拒（berry-sign 面应过——现场对账）",
                p.display()
            );
            n += 1;
        }
        assert!(n > 0, "E2E: 目录内零 .bap 件");
    }

    fn cpio_pack_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, payload) in entries {
            let mut nbuf = name.as_bytes().to_vec();
            nbuf.push(0);
            out.extend_from_slice(b"070701");
            for i in 0..13 {
                let v = if i == 6 { payload.len() } else if i == 11 { nbuf.len() } else { 0 };
                out.extend_from_slice(format!("{v:08x}").as_bytes());
            }
            out.extend_from_slice(&nbuf);
            while out.len() % 4096 != 0 {
                out.push(0);
            }
            out.extend_from_slice(payload);
            while out.len() % 4096 != 0 {
                out.push(0);
            }
        }
        let trailer = b"TRAILER!!!\0";
        out.extend_from_slice(b"070701");
        for i in 0..13 {
            let v = if i == 11 { trailer.len() } else { 0 };
            out.extend_from_slice(format!("{v:08x}").as_bytes());
        }
        out.extend_from_slice(trailer);
        while out.len() % 4096 != 0 {
            out.push(0);
        }
        out
    }

    fn hex64(d: [u8; 32]) -> String {
        let mut s = String::with_capacity(64);
        for b in d {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    #[test]
    fn sha256sums_verified_and_tamper_rejected() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bin = b"\x7fELF\x02\x01\x01\x00test-payload-bytes";
        let sums = format!(
            "{}  manifest.toml\n{}  bin/p3verify\n",
            hex64(berry_crypto::sha256::digest(MF)),
            hex64(berry_crypto::sha256::digest(bin)),
        );
        // 1) 正样本：签名与 SHA256SUMS 全匹配
        let bap_ok = cpio_pack_entries(&[
            ("manifest.toml", MF),
            ("bin/p3verify", bin),
            ("SHA256SUMS", sums.as_bytes()),
        ]);
        let sig_ok = sign_envelope(&sk, &bap_ok, 1);
        let (mut face_ok, g_ok) = stage(&bap_ok, &sig_ok, &pk);
        assert!(verify_chain(&mut face_ok, &g_ok), "SHA256SUMS + .sig 正链必须通过");

        // 2) 负样本 A：重新签名但载荷被篡改（SHA256SUMS 仍为旧摘要）
        let tampered_bin = b"\x7fELF\x02\x01\x01\x00evil-payload-bytes";
        let bap_tamper = cpio_pack_entries(&[
            ("manifest.toml", MF),
            ("bin/p3verify", tampered_bin),
            ("SHA256SUMS", sums.as_bytes()),
        ]);
        let sig_tamper = sign_envelope(&sk, &bap_tamper, 1);
        let (mut face_t, g_t) = stage(&bap_tamper, &sig_tamper, &pk);
        assert!(!verify_chain(&mut face_t, &g_t), "载荷与 SHA256SUMS 不符必须拒收");

        // 3) 负样本 B：包内含未纳入 SHA256SUMS 覆盖的额外文件
        let sums_partial = format!("{}  manifest.toml\n", hex64(berry_crypto::sha256::digest(MF)));
        let bap_extra = cpio_pack_entries(&[
            ("manifest.toml", MF),
            ("bin/p3verify", bin),
            ("SHA256SUMS", sums_partial.as_bytes()),
        ]);
        let sig_extra = sign_envelope(&sk, &bap_extra, 1);
        let (mut face_e, g_e) = stage(&bap_extra, &sig_extra, &pk);
        assert!(!verify_chain(&mut face_e, &g_e), "漏登记条目必须拒收");
    }

    // verify_chain 走查段的拒面——负样本一律「如实签名」：签名这一关必过，拒只能
    // 来自走查自己（突变对拍验过：去掉哪条拒，哪条负样本就漏）。正对照钉尾窗：
    // 包长不是 1024 的整倍时，两遍走查的末窗都按剩余长度截；装载器认的全零页垫尾
    // （不足一个头 = 110 B）这里也认——验签助手不得比装载器严。
    #[test]
    fn chain_reject_faces() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bin = b"\x7fELF\x02\x01\x01\x00test-payload-bytes";
        let run = |bap: &[u8]| {
            let sig = sign_envelope(&sk, bap, 1);
            let (mut face, g) = stage(bap, &sig, &pk);
            verify_chain(&mut face, &g)
        };
        let mf_only = cpio_pack(MF); // 单条目、无 trailer：头页 + 数据页 = 8192 B
        let with_tail = |tail: &[u8]| [mf_only.as_slice(), tail].concat();

        assert!(run(&cpio_pack_entries(&[("manifest.toml", MF), ("bin/p3verify", bin)])), "two entries + trailer");
        assert!(run(&with_tail(&[0u8; 37])), "zero tail, archive not a 1024 multiple");
        assert!(run(&with_tail(&[0u8; 109])), "zero tail one byte short of a header");

        let sums = format!("{}  manifest.toml\n", hex64(berry_crypto::sha256::digest(MF)));
        let big_mf = vec![b'#'; MANIFEST_MAX + 1];
        let big_sums = vec![b'\n'; 2049]; // 帽 = verify_chain 的 sums_buf（2048 B）
        let mut dirty_tail = mf_only.clone();
        dirty_tail.extend_from_slice(&[0u8; 36]);
        dirty_tail.push(0xa5);
        let mut cut = cpio_pack_entries(&[("manifest.toml", MF), ("bin/p3verify", bin)]);
        cut.truncate(8192 + 10); // 第二条目只剩头页 + 数据页头 10 B：数据探出包尾
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("no manifest.toml in the archive", cpio_pack_entries(&[("bin/p3verify", bin)])),
            ("manifest.toml twice", cpio_pack_entries(&[("manifest.toml", MF), ("manifest.toml", MF)])),
            ("manifest.toml over the cap", cpio_pack_entries(&[("manifest.toml", big_mf.as_slice())])),
            (
                "SHA256SUMS twice, valid both",
                cpio_pack_entries(&[
                    ("manifest.toml", MF),
                    ("SHA256SUMS", sums.as_bytes()),
                    ("SHA256SUMS", sums.as_bytes()),
                ]),
            ),
            ("SHA256SUMS over the cap", cpio_pack_entries(&[("manifest.toml", MF), ("SHA256SUMS", big_sums.as_slice())])),
            ("zero tail 110 B: a zero-filled header is not padding", with_tail(&[0u8; 110])),
            ("garbage page after the entry", with_tail(&[0xa5u8; 4096])),
            ("short non-zero tail", with_tail(&[0xa5u8; 50])),
            ("non-zero byte at the end of a short zero tail", dirty_tail),
            ("archive cut inside the second entry's data page", cut),
        ];
        for (name, bap) in &cases {
            assert!(!run(bap), "{name}");
        }

        // 兜底前提——读败、缺件时留在缓冲里的是零与空：空清单、全零清单都得解析
        // 不过（走查之后的拒面不靠这几道单独兜）。
        assert!(berry_manifest::parse(&[]).is_err(), "empty manifest must not parse");
        assert!(berry_manifest::parse(&[0u8; MANIFEST_MAX]).is_err(), "all-zero manifest must not parse");
    }

    // SHA256SUMS 的拒面——`verify_sums_in_bap` 直接调（清单字节任给，不必逐例
    // 重签）：行形、重复、覆盖、帽，每一条都必须拒。两条正对照说明设备侧只认
    // 内容：不认行序，尾行可以不带 LF（mkapp 产面两样都钉，这里更宽——整个
    // `.bap` 先过顶层签名，宽出来的两面够不成绕过）。
    #[test]
    fn sha256sums_reject_faces() {
        let bin = b"\x7fELF\x02\x01\x01\x00test-payload-bytes";
        let dm = hex64(berry_crypto::sha256::digest(MF));
        let db = hex64(berry_crypto::sha256::digest(bin));
        let bap = cpio_pack_entries(&[("manifest.toml", MF), ("bin/p3verify", bin)]);
        let sig = sign_envelope(&unhex32(SK_HEX), &bap, 1);
        let pk = unhex32(PK_HEX);
        let line = |d: &str, n: &str| format!("{d}  {n}\n");
        let good = format!("{}{}", line(&dm, "manifest.toml"), line(&db, "bin/p3verify"));
        let check = |sums: &[u8]| -> bool {
            let (mut mem, g) = stage(&bap, &sig, &pk);
            verify_sums_in_bap(&mut mem, g.bap_off, g.bap_len, sums)
        };
        assert!(check(good.as_bytes()), "positive control");
        assert!(
            check(format!("{}{}", line(&db, "bin/p3verify"), line(&dm, "manifest.toml")).as_bytes()),
            "order-free"
        );
        assert!(check(good.trim_end_matches('\n').as_bytes()), "last line without LF");

        let mut flipped = db.clone();
        flipped.replace_range(63..64, if &db[63..64] == "0" { "1" } else { "0" });
        let too_long = format!("icons/{}.byi", "x".repeat(55)); // 6 + 55 + 4 = 65 字节
        assert_eq!(too_long.len(), 65);
        let bad: Vec<(&str, String)> = vec![
            ("empty", String::new()),
            ("blank lines only", "\n\n".to_string()),
            ("garbage", "not-a-sums-line\n".to_string()),
            ("65-byte line", "a".repeat(65)),
            ("66-byte line (hash and separator, no name)", format!("{dm}  ")),
            ("duplicate line", format!("{good}{}", line(&dm, "manifest.toml"))),
            ("uppercase hex", format!("{}{}", line(&dm.to_uppercase(), "manifest.toml"), line(&db, "bin/p3verify"))),
            ("non-hex digit", format!("{}{}", line(&format!("g{}", &dm[1..]), "manifest.toml"), line(&db, "bin/p3verify"))),
            ("short hash", format!("{}{}", line(&dm[..63], "manifest.toml"), line(&db, "bin/p3verify"))),
            ("long hash", line(&format!("0{dm}"), "manifest.toml")),
            ("one space everywhere", format!("{dm} manifest.toml\n{db} bin/p3verify\n")),
            ("three spaces", format!("{dm}   manifest.toml\n{}", line(&db, "bin/p3verify"))),
            ("tab separator", format!("{dm}\t\tmanifest.toml\n{}", line(&db, "bin/p3verify"))),
            ("leading space", format!(" {}", line(&dm, "manifest.toml"))),
            ("empty name", format!("{dm}  \n")),
            ("CRLF", format!("{}\r\n{}", line(&dm, "manifest.toml").trim_end_matches('\n'), line(&db, "bin/p3verify"))),
            ("line names SHA256SUMS", format!("{good}{}", line(&dm, "SHA256SUMS"))),
            ("name 65 bytes", format!("{good}{}", line(&dm, &too_long))),
            ("name with slash dot", format!("{good}{}", line(&dm, "icons/../bin/p3verify"))),
            ("listed but absent", format!("{good}{}", line(&dm, "icons/a.byi"))),
            ("unlisted entry", line(&dm, "manifest.toml")),
            ("tampered digest", format!("{}{}", line(&dm, "manifest.toml"), line(&dm, "bin/p3verify"))),
            ("digest off by one hex digit", format!("{}{}", line(&dm, "manifest.toml"), line(&flipped, "bin/p3verify"))),
            ("25 entries", (0..25).map(|i| line(&dm, &format!("e{i:02}"))).collect::<String>()),
        ];
        for (name, sums) in &bad {
            assert!(!check(sums.as_bytes()), "{name}");
        }

        // 包内同名条目出现两次：第二次命中已见标记，拒。
        let bap_dup = cpio_pack_entries(&[("manifest.toml", MF), ("manifest.toml", MF), ("bin/p3verify", bin)]);
        let (mut mem, g) = stage(&bap_dup, &sig, &pk);
        assert!(!verify_sums_in_bap(&mut mem, g.bap_off, g.bap_len, good.as_bytes()), "duplicate archive entry");
    }

    // SHA256SUMS 是可选件：没有它的历史包（mkapp「2 条目历史包」）验签照过；
    // 有而坏则拒——核验确实接在验签链上，不是一段没人调的代码。
    #[test]
    fn sha256sums_absent_ok_but_malformed_entry_rejects_through_chain() {
        let sk = unhex32(SK_HEX);
        let pk = unhex32(PK_HEX);
        let bin = b"\x7fELF\x02\x01\x01\x00test-payload-bytes";
        let bap_plain = cpio_pack_entries(&[("manifest.toml", MF), ("bin/p3verify", bin)]);
        let sig = sign_envelope(&sk, &bap_plain, 1);
        let (mut face, g) = stage(&bap_plain, &sig, &pk);
        assert!(verify_chain(&mut face, &g), "no SHA256SUMS: historical 2-entry package");

        let bap_bad = cpio_pack_entries(&[("manifest.toml", MF), ("bin/p3verify", bin), ("SHA256SUMS", b"garbage\n")]);
        let sig_bad = sign_envelope(&sk, &bap_bad, 1);
        let (mut face, g) = stage(&bap_bad, &sig_bad, &pk);
        assert!(!verify_chain(&mut face, &g), "malformed SHA256SUMS must reject through the chain");
    }
}
