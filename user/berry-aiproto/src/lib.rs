//! berry-aiproto —— `.bmod` 页对齐安全模型容器格式纯函数 crate
//! （ai-runtime 总体设计契约一.1 首刀：`.agents/plans/ai-runtime/design.md`
//! 「零反序列化直接映射格式 `.bmod`」——模型文件 = Ed25519 签名头 + 有界
//! TLV 超参数表 + 4096B 页对齐只读张量数据段，从格式层根绝反序列化代码
//! 执行漏洞：没有任意 Pickle、没有脚本、没有嵌套容器，只有定宽头 +
//! 平铺 TLV + 定宽段表，未知字段一律透传不解释）。「解析器即产品」
//! 家族形态（berry-fatfs/berry-partition 同款）：零 unsafe、零外部依赖
//! （只依赖仓内的 berry-crypto——签名校验的胶接面用它）、零 IO、零分配——
//! 整文件镜像经 `&[u8]` 借入，全接口零拷贝切片返回；
//! `cfg_attr(not(test), no_std)`：库本体 no_std（workspace none-target
//! 全量构建可编），test 构建放开 std 仅为测试挂具。host 测试经 justfile
//! test-host 显式行跑。消费面 = airtd 模型池按需调页 VMO 映射（契约
//! 一.2，后续刀；本刀纯新增 crate 不动消费面）。
//!
//! ## 结构执法纪律（严格 loud 拒）
//!
//! - 头部一页闭合：`header_len` ≤ [`PAGE`]（4096）且 ≥ [`PREAMBLE`] +
//!   `tlv_len` + `seg_table_len`——超参数表的有界性由页 0 物理闭合派生
//!   （契约「超参数有界 TLV 表」的机器形态），无第二套数字帽。
//! - TLV 面：平铺 `{tag u8, len u8, value}`，尾部条目截断即
//!   [`Error::TruncatedTlv`]；语义类型（ctx_len/vocab 等）归消费侧解释，
//!   本库只保证良构。
//! - 段表面：`seg_table_len` 必须恰为 [`SEG_ENTRY`]×`seg_count`，条目
//!   数为 0 即 [`Error::BadSegCount`]（无张量的模型文件拒收）。
//! - 张量段：绝对偏移 `off ≥ PAGE` 且 `off % PAGE == 0`（页对齐是
//!   零拷贝 mmap 的直接映射前提——不对齐即 [`Error::SegNotPageAligned`]/
//!   [`Error::SegOffBelowPage`]）；`len > 0` 且 `off + len ≤ 文件长`
//!   （[`Error::SegOutOfBounds`]）；量化格式 tag 域外即
//!   [`Error::UnknownQuant`]；条目里没定义的六个字节（保留位与填充）非零即
//!   [`Error::BadReserved`]（前向兼容面：未知位必须显式为零，静默吞未知位
//!   = 漂移温床）。
//! - **不执法面**：段间重叠不拒（tied weights 等别名共享是合法形态，
//!   归消费侧策略）；Ed25519 签名的密码学校验归消费侧（berry-crypto/
//!   airtd——本库只钉 [`Bmod::signed_span`] 的覆盖域与
//!   [`Bmod::signature`] 的字节面）；`flags` 除已定义位外不校验
//!   （版本化前向兼容）。
//!
//! ## 字段布局（全 LE 多字节，v1）
//!
//! - 前导（[`PREAMBLE`] = 96B）：`{0 magic "BMOD"[4], 4 version u16（=1）,
//!   6 flags u32（bit0=加密扩展卷）, 10 sig_algo u16（=0 Ed25519）,
//!   12 header_len u32, 16 signature[64], 80 tlv_len u32, 84 seg_count u16,
//!   86 seg_table_len u32, 90 reserved[6]（全零）}`。
//! - TLV 区（偏移 96 起 `tlv_len` 字节）：平铺条目 `{tag u8, len u8,
//!   value[len]}`。
//! - 段表区（TLV 后 `seg_table_len` 字节）：每条 [`SEG_ENTRY`] = 24B
//!   `{quant u16, reserved[6]（=0）, off u64, len u64}`——保留的六个字节是
//!   条目内偏移 2 到 7：头两个原本就叫保留位，后四个让 `off` 落在条目内的
//!   8 字节边界上；写面一律写零，读面一律验零。
//! - 签名覆盖域 = 除前导外的全文件（偏移 [`PREAMBLE`]..EOF，含页 0 尾
//!   填充、TLV、段表与全部张量页）——固定前导携签名自身，故排除；
//!   覆盖域由 [`Bmod::signed_span`] 单源给出。

#![cfg_attr(not(test), no_std)]

use core::fmt;

/// `.bmod` 文件魔数（偏移 0 起 4B）。
pub const MAGIC: &[u8; 4] = b"BMOD";
/// 当前格式版本（唯一接受值）。
pub const FORMAT_VERSION: u16 = 1;
/// 签名算法 tag 0 = Ed25519（唯一接受值；新算法走版本升）。
pub const SIG_ALGO_ED25519: u16 = 0;
/// flags bit0：加密扩展卷形态（`/data/models/` 按需下载面；明文系统卷
/// `/system/models/` 不置位——解密归消费侧，本库只透传）。
pub const FLAG_ENCRYPTED: u32 = 1 << 0;
/// 页大小（字节）——张量段对齐粒度与头部闭合帽共用同一物理事实。
pub const PAGE: u32 = 4096;
/// 固定前导长（字节）——签名覆盖域自此处起。
pub const PREAMBLE: u32 = 96;
/// 段表条目长（字节）。
pub const SEG_ENTRY: u32 = 24;

/// 量化格式 tag（段表 `quant` 域唯一接受集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantFormat {
    /// 4-bit 分组量化（每组 32 权重 + 1×FP16 scale）。
    Q4_0,
    /// 4-bit K-quant 中档（superblock 校准变体）。
    Q4KM,
    /// 8-bit 分组量化。
    Q8_0,
    /// 半精度浮点。
    Fp16,
    /// Brain float 16（指数域宽）。
    Bf16,
}

impl QuantFormat {
    /// tag → 枚举（域外 None）。
    pub const fn from_tag(tag: u16) -> Option<Self> {
        match tag {
            1 => Some(Self::Q4_0),
            2 => Some(Self::Q4KM),
            3 => Some(Self::Q8_0),
            4 => Some(Self::Fp16),
            5 => Some(Self::Bf16),
            _ => None,
        }
    }
    /// 枚举 → tag。
    pub const fn tag(self) -> u16 {
        match self {
            Self::Q4_0 => 1,
            Self::Q4KM => 2,
            Self::Q8_0 => 3,
            Self::Fp16 => 4,
            Self::Bf16 => 5,
        }
    }
}

/// 页 0 闭合律：头长不小于「前导 + TLV 区 + 段表」的实际和，且不超过一页。
/// 和用 64 位算——两个 u32 的长相加会越过 32 位，截断之后巨长的 TLV 区就
/// 冒充闭合了。
const fn header_closed(header_len: u32, tlv_len: u32, seg_table_len: u32) -> bool {
    let body = PREAMBLE as u64 + tlv_len as u64 + seg_table_len as u64;
    header_len as u64 >= body && header_len <= PAGE
}

/// 解析失败（loud 拒——每个变体对应一条被执法的结构律）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 魔数失配（偏移 0 非 "BMOD"）。
    BadMagic,
    /// 版本失配（非 v1）。
    BadVersion,
    /// 签名算法 tag 域外（非 0=Ed25519）。
    BadSigAlgo,
    /// `header_len` 越界（> PAGE 或 < 前导+TLV+段表的实际和；镜像比这个和还短）。
    BadHeaderLen,
    /// 前导 reserved[6] 非全零。
    BadPreambleReserved,
    /// TLV 区尾部条目截断（len 声明越过区尾）。
    TruncatedTlv,
    /// `seg_table_len` ≠ SEG_ENTRY×`seg_count`。
    SegTableLenMismatch,
    /// `seg_count` 为 0（无张量段的模型文件拒收）。
    BadSegCount,
    /// 段条目的保留位或填充非零。
    BadReserved,
    /// 量化格式 tag 域外。
    UnknownQuant,
    /// 段绝对偏移落在页 0（< PAGE——头部区不可被张量覆盖）。
    SegOffBelowPage,
    /// 段偏移非 4096 对齐（零拷贝映射前提破坏）。
    SegNotPageAligned,
    /// 段长为 0 或 `off + len` 越过文件尾。
    SegOutOfBounds,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::BadMagic => "magic 失配（非 BMOD）",
            Self::BadVersion => "版本失配（非 v1）",
            Self::BadSigAlgo => "签名算法 tag 域外（非 0=Ed25519）",
            Self::BadHeaderLen => "header_len 越界（页 0 闭合律破坏）",
            Self::BadPreambleReserved => "前导 reserved 非全零",
            Self::TruncatedTlv => "TLV 尾部条目截断",
            Self::SegTableLenMismatch => "seg_table_len ≠ 24×seg_count",
            Self::BadSegCount => "seg_count 为 0",
            Self::BadReserved => "段条目的保留位或填充非零",
            Self::UnknownQuant => "量化格式 tag 域外",
            Self::SegOffBelowPage => "段偏移落在页 0",
            Self::SegNotPageAligned => "段偏移非 4096 对齐",
            Self::SegOutOfBounds => "段长 0 或越过文件尾",
        };
        f.write_str(s)
    }
}

/// 解析后的 `.bmod` 视图（借入整文件镜像，全接口零拷贝）。
#[derive(Debug, Clone, Copy)]
pub struct Bmod<'a> {
    image: &'a [u8],
    flags: u32,
    tlv: &'a [u8],
    seg_table: &'a [u8],
}

/// 平铺 TLV 超参数条目（零拷贝视图）。
#[derive(Debug, Clone, Copy)]
pub struct HyperParam<'a> {
    pub tag: u8,
    pub value: &'a [u8],
}

/// 段表条目（零拷贝视图，张量字节经 [`Bmod::tensor`] 取）。
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub quant: QuantFormat,
    /// 绝对偏移（已执法 ≥ PAGE 且页对齐）。
    pub off: u64,
    /// 字节长（已执法 > 0 且不越文件尾）。
    pub len: u64,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

impl<'a> Bmod<'a> {
    /// 解析并结构执法整文件镜像（loud 拒；无分配、无 IO）。
    pub fn parse(image: &'a [u8]) -> Result<Self, Error> {
        if image.len() < PREAMBLE as usize || &image[0..4] != MAGIC {
            return Err(Error::BadMagic);
        }
        if le16(&image[4..6]) != FORMAT_VERSION {
            return Err(Error::BadVersion);
        }
        let flags = le32(&image[6..10]);
        if le16(&image[10..12]) != SIG_ALGO_ED25519 {
            return Err(Error::BadSigAlgo);
        }
        let header_len = le32(&image[12..16]);
        let tlv_len = le32(&image[80..84]);
        let seg_count = le16(&image[84..86]) as usize;
        let seg_table_len = le32(&image[86..90]);
        if image[90..96].iter().any(|&b| b != 0) {
            return Err(Error::BadPreambleReserved);
        }
        // 页 0 闭合律：TLV 有界性的唯一数字帽（单一事实，无第二套上限）。
        if !header_closed(header_len, tlv_len, seg_table_len) {
            return Err(Error::BadHeaderLen);
        }
        let body = PREAMBLE as usize + tlv_len as usize + seg_table_len as usize;
        if image.len() < body {
            return Err(Error::BadHeaderLen);
        }
        if seg_count == 0 {
            return Err(Error::BadSegCount);
        }
        if seg_table_len as usize != SEG_ENTRY as usize * seg_count {
            return Err(Error::SegTableLenMismatch);
        }
        // TLV 良构：平铺步进必须恰好耗尽全区（尾条目头/value 截断均拒，
        // 读 len 字节前先界检——畸形输入零 panic 是本库底线）。
        let tlv = &image[PREAMBLE as usize..PREAMBLE as usize + tlv_len as usize];
        let mut p = 0usize;
        while p < tlv.len() {
            if p + 2 > tlv.len() {
                return Err(Error::TruncatedTlv);
            }
            let l = tlv[p + 1] as usize;
            p += 2 + l;
        }
        if p != tlv.len() {
            return Err(Error::TruncatedTlv);
        }
        let seg_table =
            &image[PREAMBLE as usize + tlv_len as usize..PREAMBLE as usize + tlv_len as usize + seg_table_len as usize];
        let m = Self { image, flags, tlv, seg_table };
        // 段表逐条执法（借构造器复用同一读路径，测试构造镜像同律）。
        for i in 0..seg_count {
            _ = m.entry(i)?;
        }
        Ok(m)
    }

    fn entry(&self, i: usize) -> Result<Segment, Error> {
        let e = &self.seg_table[i * SEG_ENTRY as usize..(i + 1) * SEG_ENTRY as usize];
        let quant = QuantFormat::from_tag(le16(&e[0..2]))
            .ok_or(Error::UnknownQuant)?;
        // 条目里没定义的六个字节全零：两个保留字节，加让 off 落在条目内 8 字节边界上的
        // 四字节填充。只验头两个的话，后四个就成了没人认领、也没人验的地界。
        if e[2..8].iter().any(|&b| b != 0) {
            return Err(Error::BadReserved);
        }
        let off = le64(&e[8..16]);
        let len = le64(&e[16..24]);
        if off < PAGE as u64 {
            return Err(Error::SegOffBelowPage);
        }
        if off % PAGE as u64 != 0 {
            return Err(Error::SegNotPageAligned);
        }
        if len == 0 || off > self.image.len() as u64
            || len > self.image.len() as u64 - off
        {
            return Err(Error::SegOutOfBounds);
        }
        Ok(Segment { quant, off, len })
    }

    /// flags 面（bit0 = [`FLAG_ENCRYPTED`]）。
    pub const fn flags(&self) -> u32 {
        self.flags
    }

    /// Ed25519 签名字节（64B；密码学校验归消费侧）。
    pub fn signature(&self) -> &'a [u8; 64] {
        self.image[16..80].try_into().unwrap()
    }

    /// 签名覆盖域（偏移 PREAMBLE..EOF 的零拷贝切片——含 TLV、段表、
    /// 页 0 尾填充与全部张量页；固定前导携签名自身故排除）。
    pub fn signed_span(&self) -> &'a [u8] {
        &self.image[PREAMBLE as usize..]
    }

    /// Ed25519 签名校验（R20）：覆盖域单源 [`Bmod::signed_span`]，原语
    /// 走 berry-crypto（wycheproof 在册）；`pk` = 模型分发公钥。
    pub fn verify_signature(&self, pk: &[u8; 32]) -> bool {
        berry_crypto::ed25519::verify(pk, self.signature(), self.signed_span())
    }

    /// 平铺超参数条目迭代（良构已执法；语义解释归消费侧）。
    pub fn hyperparams(&self) -> impl Iterator<Item = HyperParam<'a>> + '_ {
        let mut p = 0usize;
        core::iter::from_fn(move || {
            if p >= self.tlv.len() {
                return None;
            }
            let tag = self.tlv[p];
            let l = self.tlv[p + 1] as usize;
            let v = &self.tlv[p + 2..p + 2 + l];
            p += 2 + l;
            Some(HyperParam { tag, value: v })
        })
    }

    /// 按 tag 取首条超参数值（未命中 None）。
    pub fn hyper(&self, tag: u8) -> Option<&'a [u8]> {
        self.hyperparams().find(|h| h.tag == tag).map(|h| h.value)
    }

    /// 段数。
    pub fn seg_count(&self) -> usize {
        self.seg_table.len() / SEG_ENTRY as usize
    }

    /// 段表条目（已执法视图）。
    ///
    /// # Panics
    ///
    /// 段号越出段表（`i >= seg_count()`）即 panic——那是调用方的错，不是输入的毛病。
    pub fn segment(&self, i: usize) -> Segment {
        self.entry(i).expect("parse 已执法，索引域内恒 Ok")
    }

    /// 第 i 段张量字节（零拷贝）。
    ///
    /// # Panics
    ///
    /// 段号越出段表即 panic，同 [`Bmod::segment`]。
    pub fn tensor(&self, i: usize) -> &'a [u8] {
        let s = self.segment(i);
        &self.image[s.off as usize..(s.off + s.len) as usize]
    }
}

/// `.bmod` 构造器（R21 写面）：超参数 TLV + 张量段 + 签名一次成件——
/// 读面 [`Bmod::parse`] 的镜像单源（布局常量共享，读写不双写）。输出
/// 缓冲由调用方持（`buf.len() ≥ BmodBuilder::output_len()`）；签名槽
/// 经 `signer` 闭包对 [`Bmod::signed_span`] 同一覆盖域计算（与校验面
/// 对拍的单源保证）。
pub struct BmodBuilder<'a> {
    hyper: &'a [(u8, &'a [u8])],
    tensors: &'a [(QuantFormat, &'a [u8])],
}

impl<'a> BmodBuilder<'a> {
    /// 超参条目（tag, value）平铺序即写入序；每值长 ≤ 255。
    pub fn new(hyper: &'a [(u8, &'a [u8])], tensors: &'a [(QuantFormat, &'a [u8])]) -> Self {
        Self { hyper, tensors }
    }

    /// 输出幅（字节）——头页 + 各段页对齐占位。
    pub fn output_len(&self) -> usize {
        let mut off = PAGE as usize;
        for (_, t) in self.tensors {
            off += (t.len() + PAGE as usize - 1) / PAGE as usize * PAGE as usize;
        }
        off
    }

    /// 成件：文件写进 `buf` 的前 [`Self::output_len`] 个字节，再往后的字节不碰；
    /// 签名经 `signer` 对覆盖域（偏移 [`PREAMBLE`]..文件尾——与读面
    /// signed_span 同律）计算后落槽。返回错误当且仅当结构律破坏（值超长/
    /// 无张量段/空的张量段/缓冲不足）——凡是读面会拒的，这里就不成件。
    pub fn build(&self, buf: &mut [u8], signer: impl FnOnce(&[u8]) -> [u8; 64]) -> Result<(), Error> {
        if self.tensors.is_empty() {
            return Err(Error::BadSegCount);
        }
        for (_, v) in self.hyper {
            if v.len() > 255 {
                return Err(Error::TruncatedTlv); // 值域超长（u8 len 面）
            }
        }
        // 读面拒段长为 0 的条目：空张量段不成件。
        if self.tensors.iter().any(|(_, t)| t.is_empty()) {
            return Err(Error::SegOutOfBounds);
        }
        let end = self.output_len();
        if buf.len() < end {
            return Err(Error::SegOutOfBounds); // 缓冲不足复用界外错误族
        }
        let tlv_len: usize = self.hyper.iter().map(|(_, v)| 2 + v.len()).sum();
        let seg_table_len = SEG_ENTRY as usize * self.tensors.len();
        let header_len = PREAMBLE as usize + tlv_len + seg_table_len;
        if header_len > PAGE as usize {
            return Err(Error::BadHeaderLen);
        }
        buf[..end].fill(0);
        buf[0..4].copy_from_slice(MAGIC);
        buf[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        buf[6..10].copy_from_slice(&0u32.to_le_bytes());
        buf[10..12].copy_from_slice(&SIG_ALGO_ED25519.to_le_bytes());
        buf[12..16].copy_from_slice(&(header_len as u32).to_le_bytes());
        buf[80..84].copy_from_slice(&(tlv_len as u32).to_le_bytes());
        buf[84..86].copy_from_slice(&(self.tensors.len() as u16).to_le_bytes());
        buf[86..90].copy_from_slice(&(seg_table_len as u32).to_le_bytes());
        let mut p = PREAMBLE as usize;
        for (tag, v) in self.hyper {
            buf[p] = *tag;
            buf[p + 1] = v.len() as u8;
            buf[p + 2..p + 2 + v.len()].copy_from_slice(v);
            p += 2 + v.len();
        }
        let mut off = PAGE as u64;
        for (i, (q, t)) in self.tensors.iter().enumerate() {
            let e = PREAMBLE as usize + tlv_len + SEG_ENTRY as usize * i;
            buf[e..e + 2].copy_from_slice(&q.tag().to_le_bytes());
            buf[e + 8..e + 16].copy_from_slice(&off.to_le_bytes());
            let len = t.len() as u64;
            buf[e + 16..e + 24].copy_from_slice(&len.to_le_bytes());
            buf[off as usize..off as usize + t.len()].copy_from_slice(t);
            off += (t.len() as u64 + PAGE as u64 - 1) / PAGE as u64 * PAGE as u64;
        }
        // 签名覆盖域 = PREAMBLE..文件尾（与读面 signed_span 同一常量单源）。缓冲比文件长的
        // 时候尾巴不算：读面验的是文件，不是调用方的缓冲。
        let sig = signer(&buf[PREAMBLE as usize..end]);
        buf[16..80].copy_from_slice(&sig);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 合成镜像构造器（与 v1 布局同源；测试专用，非产品面）。
    struct Fixture {
        buf: Vec<u8>,
    }

    impl Fixture {
        fn new(tlv: &[(u8, &[u8])], segs: &[(u16, u64)]) -> Self {
            let tlv_len: usize = tlv.iter().map(|(_, v)| 2 + v.len()).sum();
            let seg_len = 24 * segs.len();
            let mut buf = vec![0u8; PREAMBLE as usize + tlv_len + seg_len];
            buf[0..4].copy_from_slice(MAGIC);
            buf[4..6].copy_from_slice(&1u16.to_le_bytes());
            buf[6..10].copy_from_slice(&0u32.to_le_bytes());
            buf[10..12].copy_from_slice(&0u16.to_le_bytes());
            buf[12..16].copy_from_slice(
                &(PREAMBLE + tlv_len as u32 + seg_len as u32).to_le_bytes(),
            );
            // signature 摄 64B 非零样式字节（校验零拷贝回读）。
            for (i, b) in buf[16..80].iter_mut().enumerate() {
                *b = (i % 251) as u8;
            }
            buf[80..84].copy_from_slice(&(tlv_len as u32).to_le_bytes());
            buf[84..86]
                .copy_from_slice(&(segs.len() as u16).to_le_bytes());
            buf[86..90]
                .copy_from_slice(&(seg_len as u32).to_le_bytes());
            let mut p = PREAMBLE as usize;
            for (tag, v) in tlv {
                buf[p] = *tag;
                buf[p + 1] = v.len() as u8;
                buf[p + 2..p + 2 + v.len()].copy_from_slice(v);
                p += 2 + v.len();
            }
            let mut off = 4096u64;
            for (i, (quant, len)) in segs.iter().enumerate() {
                let e = PREAMBLE as usize + tlv_len + 24 * i;
                buf[e..e + 2].copy_from_slice(&quant.to_le_bytes());
                buf[e + 8..e + 16].copy_from_slice(&off.to_le_bytes());
                buf[e + 16..e + 24].copy_from_slice(&len.to_le_bytes());
                off += len.div_ceil(4096) * 4096;
            }
            buf.resize(off as usize, 0xA5);
            Self { buf }
        }
    }

    const TAG_CTX: u8 = 1;

    #[test]
    fn roundtrip_ok() {
        let f = Fixture::new(
            &[(TAG_CTX, &1024u32.to_le_bytes()), (7, b"bert")],
            &[(QuantFormat::Q4_0.tag(), 4096), (QuantFormat::Fp16.tag(), 4100)],
        );
        let m = Bmod::parse(&f.buf).unwrap();
        assert_eq!(m.flags(), 0);
        assert_eq!(m.seg_count(), 2);
        assert_eq!(m.hyper(TAG_CTX), Some(&1024u32.to_le_bytes()[..]));
        assert_eq!(m.hyper(7), Some(&b"bert"[..]));
        assert_eq!(m.hyper(9), None);
        let hs: Vec<_> = m.hyperparams().collect();
        assert_eq!(hs.len(), 2);
        assert_eq!(m.segment(0).quant, QuantFormat::Q4_0);
        assert_eq!(m.segment(0).off, 4096);
        assert_eq!(m.segment(1).off, 8192); // 首段 4096B 占一页后对齐推进
        assert_eq!(m.tensor(1).len(), 4100);
        assert_eq!(m.tensor(1)[0], 0xA5);
    }

    #[test]
    fn signature_and_signed_span() {
        let f = Fixture::new(&[], &[(QuantFormat::Q8_0.tag(), 4096)]);
        let m = Bmod::parse(&f.buf).unwrap();
        assert_eq!(m.signature().len(), 64);
        assert_eq!(m.signature()[0], 0);
        assert_eq!(m.signature()[63], 63 % 251);
        // 覆盖域 = 前导外全文件。
        assert_eq!(m.signed_span().len(), f.buf.len() - PREAMBLE as usize);
    }

    #[test]
    fn bad_magic() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[0] = b'X';
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadMagic);
    }

    #[test]
    fn bad_version() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[4..6].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadVersion);
    }

    #[test]
    fn bad_sig_algo() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[10..12].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadSigAlgo);
    }

    #[test]
    fn bad_preamble_reserved() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[95] = 1;
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadPreambleReserved);
    }

    #[test]
    fn header_len_page_closure() {
        // TLV 超过页 0 容量：header_len 必然 > PAGE，页 0 闭合律拒。
        let big = [7u8; 4000];
        let f = Fixture::new(&[(2, &big)], &[(1, 4096)]);
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadHeaderLen);
    }

    #[test]
    fn header_len_below_body() {
        let mut f = Fixture::new(&[(1, &[9, 9])], &[(1, 4096)]);
        f.buf[12..16].copy_from_slice(&(PREAMBLE + 4 + 24 - 1).to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadHeaderLen);
    }

    #[test]
    fn truncated_tlv() {
        let mut f = Fixture::new(&[(1, &[1, 2, 3, 4])], &[(1, 4096)]);
        // 尾条目截断：tlv_len 声明覆盖到条目头但不含全部 value。
        f.buf[80..84].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::TruncatedTlv);
    }

    #[test]
    fn tlv_one_byte_tail() {
        let mut f = Fixture::new(&[(1, &[1, 2, 3, 4])], &[(1, 4096)]);
        // 1 字节尾巴：len 字节本身缺失——界检腿，畸形输入零 panic。
        f.buf[80..84].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::TruncatedTlv);
    }

    #[test]
    fn seg_table_len_mismatch() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        // 段表声明 25B ≠ 24×1；header_len 同步抬到 121 保持页 0 闭合律
        // 绿——单打段表失配腿（否则 BadHeaderLen 先响）。
        f.buf[12..16].copy_from_slice(&121u32.to_le_bytes());
        f.buf[86..90].copy_from_slice(&25u32.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegTableLenMismatch);
    }

    #[test]
    fn seg_count_zero() {
        let f = Fixture::new(&[], &[]);
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadSegCount);
    }

    #[test]
    fn seg_off_below_page() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        let e = PREAMBLE as usize;
        f.buf[e + 8..e + 16].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegOffBelowPage);
    }

    #[test]
    fn seg_not_page_aligned() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        let e = PREAMBLE as usize;
        f.buf[e + 8..e + 16].copy_from_slice(&4097u64.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegNotPageAligned);
    }

    #[test]
    fn seg_out_of_bounds() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        let e = PREAMBLE as usize;
        f.buf[e + 16..e + 24].copy_from_slice(&4097u64.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegOutOfBounds);
        f.buf[e + 16..e + 24].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegOutOfBounds);
    }

    #[test]
    fn unknown_quant() {
        let f = Fixture::new(&[], &[(6, 4096)]);
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::UnknownQuant);
    }

    #[test]
    fn seg_reserved_nonzero() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[PREAMBLE as usize + 2] = 9;
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadReserved);
    }

    #[test]
    fn verify_signature_roundtrip_tamper_and_wrong_key() {
        // 真密钥对（berry-crypto 原语自产）：签名覆盖域与校验胶接对拍。
        let sk = [7u8; 32];
        let pk = berry_crypto::ed25519::public_key(&sk);
        let mut f = Fixture::new(&[(1, &42u32.to_le_bytes())], &[(1, 4096)]);
        // 签名覆盖域 = signed_span；写回头部签名槽。
        let span_start = PREAMBLE as usize;
        let span = f.buf[span_start..].to_vec();
        let sig = berry_crypto::ed25519::sign(&sk, &span);
        f.buf[16..80].copy_from_slice(&sig);
        let m = Bmod::parse(&f.buf).unwrap();
        assert!(m.verify_signature(&pk));
        // 篡改张量字节 → 拒。
        let last = f.buf.len() - 1;
        f.buf[last] ^= 0x01;
        let m2 = Bmod::parse(&f.buf).unwrap();
        assert!(!m2.verify_signature(&pk));
        // 错公钥 → 拒。
        let bad_pk = [9u8; 32];
        assert!(!m2.verify_signature(&bad_pk));
        // 恢复后原签名仍过（结构未变）。
        f.buf[last] ^= 0x01;
        let m3 = Bmod::parse(&f.buf).unwrap();
        assert!(m3.verify_signature(&pk));
    }

    #[test]
    fn builder_roundtrip_with_signature() {
        let sk = [3u8; 32];
        let pk = berry_crypto::ed25519::public_key(&sk);
        let t0 = [0xA5u8; 4096];
        let t1 = [0x5Au8; 4100];
        let ctx = 2048u32.to_le_bytes();
        let hyper = [(1u8, &ctx[..]), (7u8, &b"bert"[..])];
        let tensors = [(QuantFormat::Q4_0, &t0[..]), (QuantFormat::Bf16, &t1[..])];
        let b = BmodBuilder::new(&hyper, &tensors);
        let mut buf = vec![0u8; b.output_len()];
        b.build(&mut buf, |span| berry_crypto::ed25519::sign(&sk, span)).unwrap();
        let m = Bmod::parse(&buf).unwrap();
        assert_eq!(m.seg_count(), 2);
        assert_eq!(m.tensor(0), &t0[..]);
        assert_eq!(m.tensor(1), &t1[..]);
        assert_eq!(m.hyper(1), Some(&ctx[..]));
        assert!(m.verify_signature(&pk));
        // 篡改任一张量字节 → 验签拒（覆盖域含全部张量页）。
        let last = buf.len() - 1;
        buf[last] ^= 1;
        assert!(!Bmod::parse(&buf).unwrap().verify_signature(&pk));
    }

    #[test]
    fn builder_loud_rejects() {
        // 无张量段拒；值超 255 拒；缓冲不足拒。
        let b = BmodBuilder::new(&[], &[]);
        let mut buf = vec![0u8; PAGE as usize];
        assert_eq!(
            b.build(&mut buf, |_| [0u8; 64]).unwrap_err(),
            Error::BadSegCount
        );
        let long = [0u8; 256];
        let t16 = [0u8; 16];
        let hyper2 = [(1u8, &long[..])];
        let tensors2 = [(QuantFormat::Q8_0, &t16[..])];
        let b2 = BmodBuilder::new(&hyper2, &tensors2);
        assert_eq!(
            b2.build(&mut buf, |_| [0u8; 64]).unwrap_err(),
            Error::TruncatedTlv
        );
        let t4096 = [1u8; 4096];
        let tensors3 = [(QuantFormat::Q8_0, &t4096[..])];
        let b3 = BmodBuilder::new(&[], &tensors3);
        let mut small = vec![0u8; PAGE as usize];
        assert_eq!(
            b3.build(&mut small, |_| [0u8; 64]).unwrap_err(),
            Error::SegOutOfBounds
        );
    }

    #[test]
    fn encrypted_flag_passthrough() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        f.buf[6..10].copy_from_slice(&FLAG_ENCRYPTED.to_le_bytes());
        let m = Bmod::parse(&f.buf).unwrap();
        assert_eq!(m.flags() & FLAG_ENCRYPTED, FLAG_ENCRYPTED);
    }

    #[test]
    fn truncated_image_rejected() {
        let f = Fixture::new(&[], &[(1, 4096)]);
        let m = &f.buf[..f.buf.len() - 1];
        // 段越界（off+len 越文件尾）而非 panic——截尾镜像 loud 拒。
        assert_eq!(Bmod::parse(m).unwrap_err(), Error::SegOutOfBounds);
        assert_eq!(Bmod::parse(&f.buf[..10]).unwrap_err(), Error::BadMagic);
    }

    // ——— 对抗巡检（2026-12-08，i18n-cli-ai 车道）———

    #[test]
    fn the_six_undefined_bytes_of_a_segment_entry_must_be_zero() {
        // 两条目各 24 字节：条目 0 在偏移 96，条目 1 在 120。逐字节改成三个值。
        for entry in 0..2usize {
            for byte in 0..24usize {
                for value in [1u8, 0x80, 0xFF] {
                    let mut f = Fixture::new(&[], &[(1, 4096), (2, 8192)]);
                    f.buf[PREAMBLE as usize + 24 * entry + byte] = value;
                    // 条目内偏移 2 到 7 是没人定义的六个字节（两个保留位加四字节填充）：非零即拒。
                    if (2..8).contains(&byte) {
                        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::BadReserved, "条目 {entry} 偏移 {byte}");
                    } else if let Err(e) = Bmod::parse(&f.buf) {
                        // 别的字节改坏了报别的错，唯独不报保留位。
                        assert_ne!(e, Error::BadReserved, "条目 {entry} 偏移 {byte}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_builder_writes_and_signs_exactly_the_file_even_in_a_longer_buffer() {
        let sk = [3u8; 32];
        let pk = berry_crypto::ed25519::public_key(&sk);
        let tensors = [(QuantFormat::Q4_0, &[0xA5u8; 100][..])];
        let b = BmodBuilder::new(&[], &tensors);
        let end = b.output_len();
        assert_eq!(end, 2 * PAGE as usize, "头一页加一段一页");
        // 缓冲比文件长 5000 字节，尾巴上带着调用方自己的字节。
        let mut buf = vec![0xEEu8; end + 5000];
        let mut signed = 0;
        b.build(&mut buf, |span| {
            signed = span.len();
            berry_crypto::ed25519::sign(&sk, span)
        })
        .unwrap();
        assert_eq!(signed, end - PREAMBLE as usize, "签名盖到文件尾为止");
        assert!(buf[end..].iter().all(|&byte| byte == 0xEE), "文件之外的字节不碰");
        // 成的件是缓冲的前 output_len 个字节：读面回读得出、验得过。
        let m = Bmod::parse(&buf[..end]).unwrap();
        assert_eq!(m.tensor(0), tensors[0].1);
        assert!(m.verify_signature(&pk));
    }

    #[test]
    fn an_empty_tensor_is_refused_by_the_builder() {
        let empty: &[u8] = &[];
        let sixteen = [7u8; 16];
        // 只有空段；空段夹在后头。读面拒段长为 0 的条目，写面交出去的件必须读得回来。
        let only = [(QuantFormat::Q8_0, empty)];
        let mixed = [(QuantFormat::Q8_0, &sixteen[..]), (QuantFormat::Fp16, empty)];
        for tensors in [&only[..], &mixed[..]] {
            let b = BmodBuilder::new(&[], tensors);
            let mut buf = vec![0u8; b.output_len()];
            assert_eq!(b.build(&mut buf, |_| [0u8; 64]).err(), Some(Error::SegOutOfBounds), "{tensors:?}");
        }
    }

    #[test]
    fn the_page_zero_closure_law_never_wraps() {
        // 和不越过 32 位：两头都判得出。
        assert!(header_closed(120, 0, 24));
        assert!(header_closed(PAGE, 0, 24));
        assert!(!header_closed(119, 0, 24));
        assert!(!header_closed(PAGE + 1, 0, 24));
        assert!(header_closed(PAGE, PAGE - PREAMBLE - 48, 48));
        assert!(!header_closed(PAGE, PAGE - PREAMBLE - 48 + 1, 48));
        // 和越过 32 位：96 + u32::MAX + 24 按 32 位截断是 119——截断了，头长 119 到 4096 就冒充闭合。
        assert!(!header_closed(119, u32::MAX, 24));
        assert!(!header_closed(PAGE, u32::MAX, 24));
        assert!(!header_closed(0, u32::MAX, u32::MAX));
        assert!(!header_closed(PAGE, 1 << 31, 1 << 31));
    }

    #[test]
    fn segment_bounds_at_the_edges() {
        let mut f = Fixture::new(&[], &[(1, 4096)]);
        let e = PREAMBLE as usize;
        assert_eq!(f.buf.len(), 8192, "头一页加一段一页");
        // 段尾恰是文件尾：收。
        f.buf[e + 8..e + 16].copy_from_slice(&4096u64.to_le_bytes());
        f.buf[e + 16..e + 24].copy_from_slice(&4096u64.to_le_bytes());
        let m = Bmod::parse(&f.buf).unwrap();
        assert_eq!((m.segment(0).off, m.segment(0).len), (4096, 4096));
        assert_eq!(m.tensor(0).len(), 4096);
        // 比文件尾多一字节；偏移落在文件尾上；长是 u64 的最大值；偏移是页对齐的极大值。
        // 都是越界，哪一步都不溢出。
        let top = u64::MAX - 4095; // 0xFFFF_FFFF_FFFF_F000：页对齐
        for (off, len) in [(4096u64, 4097u64), (8192, 1), (4096, u64::MAX), (top, 1), (top, u64::MAX)] {
            f.buf[e + 8..e + 16].copy_from_slice(&off.to_le_bytes());
            f.buf[e + 16..e + 24].copy_from_slice(&len.to_le_bytes());
            assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegOutOfBounds, "偏移 {off} 长 {len}");
        }
        // 偏移是 u64 的最大值：先不过对齐那一关。
        f.buf[e + 8..e + 16].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(Bmod::parse(&f.buf).unwrap_err(), Error::SegNotPageAligned);
    }

    #[test]
    fn tlv_edges() {
        // 空值的条目；同名条目取首条；头长恰是实际和与抬到整页都闭合。
        let f = Fixture::new(&[(5, &[]), (5, &[1])], &[(1, 4096)]);
        assert_eq!(f.buf[12..16], (PREAMBLE + 5 + 24).to_le_bytes(), "夹具写的头长恰是实际和：96 + 5 + 24");
        let m = Bmod::parse(&f.buf).unwrap();
        let all: Vec<_> = m.hyperparams().map(|h| (h.tag, h.value)).collect();
        assert_eq!(all, vec![(5, &b""[..]), (5, &b"\x01"[..])]);
        assert_eq!(m.hyper(5), Some(&b""[..]));
        let mut padded = f;
        padded.buf[12..16].copy_from_slice(&PAGE.to_le_bytes());
        assert!(Bmod::parse(&padded.buf).is_ok(), "头长抬到整页也闭合");
    }

    #[test]
    fn every_single_byte_change_and_every_truncation_never_panics() {
        // 两段：4096 占第 1 页，4100 占第 2、3 页；文件是四页 4096 + 4096 + 8192 = 16384 字节，
        // 第二段的尾巴在 8192 + 4100 = 12292，往后到文件尾都是填充。逐字节改成三个值、逐长度截断。
        let f = Fixture::new(&[(1, &[1, 2, 3])], &[(1, 4096), (4, 4100)]);
        assert_eq!(f.buf.len(), 16384);
        for at in 0..f.buf.len() {
            for value in [0x00u8, 0xFF, f.buf[at] ^ 0x01] {
                let mut image = f.buf.clone();
                image[at] = value;
                if let Ok(m) = Bmod::parse(&image) {
                    for i in 0..m.seg_count() {
                        assert!(m.tensor(i).len() > 0, "偏移 {at} 改成 {value}: 收下的件里段长恒正");
                    }
                }
            }
        }
        for len in 0..f.buf.len() {
            let got = Bmod::parse(&f.buf[..len]);
            if len < 12292 {
                assert!(got.is_err(), "截到 {len} 字节：有段被截掉，拒");
            } else {
                assert!(got.is_ok(), "截到 {len} 字节：只截掉尾填充，照收");
            }
        }
    }

    #[test]
    #[should_panic]
    fn an_out_of_range_segment_index_panics() {
        let f = Fixture::new(&[], &[(1, 4096)]);
        let _ = Bmod::parse(&f.buf).unwrap().segment(1);
    }

    #[test]
    #[should_panic]
    fn an_out_of_range_tensor_index_panics() {
        let f = Fixture::new(&[], &[(1, 4096)]);
        let _ = Bmod::parse(&f.buf).unwrap().tensor(1);
    }
}
