//! 控制台字体统一面：ASCII 窄形 + CJK 常用集宽形 + Latin 窄形 + 增量
//! UTF-8 解码。x86 EFI 窗口（arch/x86_64）与 aarch64 内核镜像控制台
//! （kernel/src/linear_console.rs）双消费的单源 crate。
//!
//! 字形数据在 [`font_data`]（生成件，`tools/genconfont.py` 产——字源
//! BerrySansSC-Regular.otf，思源黑体 SC 仓内子集，SIL OFL 1.1；勿手编生成物）。
//! 位图口径与 berry-bootlog 的 cjk16 对偶：行自上而下、字节内 MSB=最左列；
//! 宽形 16×16 每行两字节（[0]=列 0..=7、[1]=列 8..=15）；窄形 8×16。
//!
//! 查表零分配：ASCII 定长数组直下标；CJK/Latin 升序表二分。占位框是
//! 合成件（解码失败或无字形的码点画它，一格）。

#![no_std]

pub mod vt;

#[path = "font_data.rs"]
mod font_data;

pub use font_data::{ASCII_FIRST, ASCII_LAST, CJK_COUNT};

use font_data::{CJK_CODES, CJK_GLYPHS, CON_ASCII, NARROW_CODES, NARROW_GLYPHS, PLACEHOLDER};

/// 共享字形的有序码点表。仅供同一镜像中的紧凑索引使用，下标不是持久化格式。
pub const WIDE_CODEPOINTS: &[u32] = &CJK_CODES;
/// 非 ASCII 窄形，与 [`narrow`] 和 [`large_narrow`] 使用同一顺序。
pub const NARROW_CODEPOINTS: &[u32] = &NARROW_CODES;

/// 窄形格宽（像素）。
pub const GLYPH_W: usize = 8;
/// 窄形格高（像素）；宽形同高、宽 16。
pub const GLYPH_H: usize = 16;

/// 表长钉板（编译期）：生成物与 API 的结构契约。
const _: () = {
    assert!(CON_ASCII.len() == (ASCII_LAST - ASCII_FIRST + 1) as usize);
    assert!(CJK_CODES.len() == CJK_COUNT);
    assert!(CJK_GLYPHS.len() == CJK_COUNT);
    assert!(NARROW_CODES.len() == NARROW_GLYPHS.len());
    assert!(PLACEHOLDER.len() == 16);
};

/// ASCII 窄形（8×16，16 行字节，MSB=最左列）。域外（控制符/DEL）返 `None`。
pub fn ascii(ch: u8) -> Option<&'static [u8; 16]> {
    (ASCII_FIRST..=ASCII_LAST).contains(&ch).then(|| {
        // SAFETY-free 定长索引：长度钉板已证 len == 域宽。
        &CON_ASCII[(ch - ASCII_FIRST) as usize]
    })
}

/// CJK 宽形（16×16，32 字节；含 GB2312 符号区全宽形——§©± 等）。升序表
/// 二分；查不到返 `None`。
pub fn wide(cp: u32) -> Option<&'static [u8; 32]> {
    CJK_CODES.binary_search(&cp).ok().map(|i| &CJK_GLYPHS[i])
}

/// 窄形非 ASCII（Latin-1 补充 + 拉丁扩展 A 子集，8×16）。升序表二分。
pub fn narrow(cp: u32) -> Option<&'static [u8; 16]> {
    NARROW_CODES.binary_search(&cp).ok().map(|i| &NARROW_GLYPHS[i])
}

/// 28×28 宽形，按行连续打包，不按行补齐；每形 98 字节。
pub fn large_wide(cp: u32) -> Option<&'static [u8; 98]> {
    static DATA: &[u8; CJK_COUNT * 98] = include_bytes!("wide28.bin");
    let i = CJK_CODES.binary_search(&cp).ok()?;
    DATA.get(i * 98..(i + 1) * 98)?.try_into().ok()
}

/// 16×32 窄形覆盖率，逐行每字节两个像素，左侧占高四位。
/// 由 genconfont.py 按 ASCII、NARROW_CODES 顺序生成。
pub fn large_narrow(cp: u32) -> Option<&'static [u8; 256]> {
    static DATA: &[u8; (CON_ASCII.len() + NARROW_CODES.len()) * 256] =
        include_bytes!("narrow16x32.bin");
    let i = if (ASCII_FIRST as u32..=ASCII_LAST as u32).contains(&cp) {
        (cp - ASCII_FIRST as u32) as usize
    } else {
        CON_ASCII.len() + NARROW_CODES.binary_search(&cp).ok()?
    };
    DATA.get(i * 256..(i + 1) * 256)?.try_into().ok()
}

/// 占位框（8×16 合成件）：解码失败或无字形的码点画它。
pub fn placeholder() -> &'static [u8; 16] {
    &PLACEHOLDER
}

/// 码点占几格：宽形 2，其余 1（含将画占位框的码点）。
pub fn width_of(cp: u32) -> usize {
    if wide(cp).is_some() {
        2
    } else {
        1
    }
}

/// 增量 UTF-8 解码器：控制台按字节收（`put`/`write`），跨字节码点在此
/// 拼装。
///
/// - 控制字节（< 0x20）不应进本解码器——消费方先按控制语义处理并
///   `reset()`；
/// - 非法序列（非法起始、续字节缺、超界、代理区、过长编码）当次即吐
///   `None` 并复位（宁缺勿猜，画占位框），不留毒状态。
#[derive(Clone, Copy)]
pub struct Utf8 {
    /// 剩余续字节数（0 = 空闲等首字节）。
    need: u8,
    /// 已拼装的高位累积。
    acc: u32,
}

impl Utf8 {
    pub const fn new() -> Self {
        Self { need: 0, acc: 0 }
    }

    pub const fn reset(&mut self) {
        self.need = 0;
        self.acc = 0;
    }

    /// 喂一个字节；完整码点吐 `Some(cp)`，非法序列吐 `None`（已复位）。
    /// ASCII（< 0x80）恒当次成码。**非续字节打断半途序列时本字节按新首
    /// 字节再处理**（Linux VT 不吞键——`E4 'z'` 序列废掉且 'z' 照常成码）。
    /// const fn——可在编译期钉板验证。
    pub const fn push(&mut self, b: u8) -> Option<u32> {
        if self.need != 0 && b & 0xC0 != 0x80 {
            // 打断：复位，本字节落回首字节解析。
            self.need = 0;
            self.acc = 0;
        }
        if self.need == 0 {
            match b {
                0x00..=0x7F => return Some(b as u32),
                0xC2..=0xDF => {
                    self.need = 1;
                    self.acc = (b & 0x1F) as u32;
                }
                0xE0..=0xEF => {
                    self.need = 2;
                    self.acc = (b & 0x0F) as u32;
                }
                0xF0..=0xF4 => {
                    self.need = 3;
                    self.acc = (b & 0x07) as u32;
                }
                // 0x80..=0xBF（孤续字节）与 0xF5..=0xFF（超界）非法。
                _ => return None,
            }
            return None;
        }
        // E0 的首个续字节须 >= A0，F0 的须 >= 90；否则会把过长编码
        // 误当作合法的双字节或三字节码点。合法 F0 首续后 acc 必非零。
        if self.acc == 0 && ((self.need == 2 && b < 0xA0) || (self.need == 3 && b < 0x90)) {
            self.reset();
            return None;
        }
        // 续字节 0x80..=0xBF。
        self.acc = (self.acc << 6) | (b & 0x3F) as u32;
        self.need -= 1;
        if self.need == 0 {
            let cp = self.acc;
            self.acc = 0;
            // 过长编码（ASCII 区）与代理区/超界拒绝。
            if cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF) || cp < 0x80 {
                return None;
            }
            Some(cp)
        } else {
            None
        }
    }
}

/// 纯函数一步解码（原子量/字段存态的消费侧用）：`state` 低 4 位 = 剩余
/// 续字节数、位 8..=39 = 拼装累积；`0` 即空闲。返回（新状态, 完整码点）。
/// 非法序列吐 `None` 且新状态已归零（无毒状态）。
pub fn decode_step(state: u64, b: u8) -> (u64, Option<u32>) {
    let mut d = Utf8 {
        need: (state & 0xF) as u8,
        acc: (state >> 8) as u32,
    };
    let out = d.push(b);
    (((d.acc as u64) << 8) | d.need as u64, out)
}

const _: () = {
    // 解码器形制钉板（const 求值）：ASCII 即成、三/四字节拼装、超界即拒、
    // 拒后无残留、打断不吞键。
    let mut d = Utf8::new();
    assert!(matches!(d.push(b'A'), Some(0x41)));
    assert!(matches!(d.push(0xE4), None));
    assert!(matches!(d.push(0xB8), None));
    assert!(matches!(d.push(0xAD), Some(0x4E2D))); // 中
    assert!(matches!(d.push(0xFF), None)); // 超界即拒
    assert!(matches!(d.push(b'x'), Some(0x78))); // 拒后无残留
    assert!(matches!(d.push(0xC3), None)); // 两字节首
    assert!(matches!(d.push(0xA9), Some(0xE9))); // é
    assert!(matches!(d.push(0xE4), None)); // 三字节首
    assert!(matches!(d.push(b'z'), Some(0x7A))); // 打断不吞键：'z' 照常成码
    assert!(matches!(d.push(0xED), None)); // 代理区三字节首
    assert!(matches!(d.push(0xA0), None));
    assert!(matches!(d.push(0x80), None)); // 拼出 D800 拒 + 复位
    assert!(matches!(d.push(0xE0), None));
    assert!(matches!(d.push(0x9F), None) && d.need == 0);
    assert!(matches!(d.push(0xF0), None));
    assert!(matches!(d.push(0x8F), None) && d.need == 0);
    assert!(matches!(d.push(0xE0), None));
    assert!(matches!(d.push(0xA0), None));
    assert!(matches!(d.push(0x80), Some(0x800)));
    assert!(matches!(d.push(0xF0), None));
    assert!(matches!(d.push(0x90), None));
    assert!(matches!(d.push(0x80), None));
    assert!(matches!(d.push(0x80), Some(0x10000)));
    assert!(matches!(d.push(0xF0), None)); // 四字节首
    assert!(matches!(d.push(0x9F), None));
    assert!(matches!(d.push(0x98), None));
    assert!(matches!(d.push(0x80), Some(0x1F600))); // 😀
};
