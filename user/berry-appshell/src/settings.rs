//! settings —— 设置页两持久键的 canonical 编解码（2026-12-08 自 berry-launcher
//! 的 settings_io 抽取）。I/O 半程在 [`crate::conf`]，读写策略（缺席回默认、
//! 坏件诊断后回默认、写失败非致命）与三把键留在启动器。搬家的原因同
//! [`crate::launchgate`]：launcher 只编得进 musl 目标，它的单元测试宿主上跑不了；
//! 编解码挪到这里，`cargo test -p berry-appshell` 每趟 test-host 都跑。
//!
//! - **BOOT.JSN**：boot 模式默认键。canonical 两形 `{"boot":"splash"}`（17B，
//!   默认档——图形 splash 相）/ `{"boot":"verbose"}`（18B——串口滚屏相）。
//! - **SETTINGS.JSN**：其余设置项。canonical 单形（键序字典序固定、无空白）：
//!   `{"anim":1,"theme":0,"volume":500}`——`anim` 0/1 动画开关、`theme` 0/1
//!   light/dark、`volume` 0..=1000 permille。
//!
//! 解析：boot 文档是 canonical 子串精确匹配（fail-closed，前缀/异字节一律不认）；
//! 设置文档三键各自独立扫描——容忍键序与未知键，缺键保持默认，非数字值视同缺键，
//! 值超域钳到帽上。代码逐字搬来，行为零变化；只有两处诊断行改经宿主绑定表的
//! `diag` 发（启动器绑的前缀就是 `launcher`，落盘的行同字）。

use crate::host::diag;

/// boot 模式两档（波1 设计：图形 splash 为默认形态；verbose = 串口
/// 滚屏相——fbinfo 第 6 域 gui_mode 的既有双档投影）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootMode {
    Splash,
    Verbose,
}

impl BootMode {
    /// canonical JSON 值字面（单源——emit 与文档对拍锚点）。
    pub fn word(self) -> &'static [u8] {
        match self {
            BootMode::Splash => b"splash",
            BootMode::Verbose => b"verbose",
        }
    }
    /// 全键 canonical 文档（canonical 单簇原子写的净载荷；有效长 =
    /// [`Self::canonical_len`]，余零填充）。
    pub fn canonical(self) -> [u8; 24] {
        const HEAD: &[u8] = br#"{"boot":""#;
        let mut out = [0u8; 24];
        out[..HEAD.len()].copy_from_slice(HEAD);
        let w = self.word();
        out[HEAD.len()..HEAD.len() + w.len()].copy_from_slice(w);
        let n = HEAD.len() + w.len();
        out[n] = b'"';
        out[n + 1] = b'}';
        out
    }
    /// canonical 全长。
    pub fn canonical_len(self) -> usize {
        br#"{"boot":""#.len() + self.word().len() + 2
    }
}

/// 其余设置项真值面（SETTINGS.JSN 的 Owned 镜像）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// 音量 0..=1000 permille（Slider 同域）。
    pub volume: u32,
    /// 动画开关（true = 开）。
    pub anim: bool,
    /// 主题（true = dark）。
    pub dark: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume: 500,
            anim: true,
            dark: false,
        }
    }
}

impl Settings {
    /// canonical 全文档（键序字典序 anim/theme/volume 固定、无空白——
    /// 宿主侧字节对拍锚点；有效长 = [`Self::canonical_len`]，余零填充）。
    pub fn canonical(&self) -> [u8; 48] {
        let mut out = [0u8; 48];
        let mut n = 0usize;
        let put = |out: &mut [u8; 48], n: &mut usize, s: &[u8]| {
            out[*n..*n + s.len()].copy_from_slice(s);
            *n += s.len();
        };
        put(&mut out, &mut n, br#"{"anim":"#);
        put(&mut out, &mut n, if self.anim { b"1" } else { b"0" });
        put(&mut out, &mut n, b",\"theme\":");
        put(&mut out, &mut n, if self.dark { b"1" } else { b"0" });
        put(&mut out, &mut n, b",\"volume\":");
        let v = self.volume.min(1000);
        let mut digs = [0u8; 4];
        let dn = if v >= 1000 {
            digs.copy_from_slice(b"1000");
            4
        } else {
            let mut m = [b'0'; 3];
            m[0] = b'0' + (v / 100) as u8;
            m[1] = b'0' + (v / 10 % 10) as u8;
            m[2] = b'0' + (v % 10) as u8;
            let first = if v >= 100 {
                0
            } else if v >= 10 {
                1
            } else {
                2
            };
            digs[..3 - first].copy_from_slice(&m[first..]);
            3 - first
        };
        put(&mut out, &mut n, &digs[..dn]);
        put(&mut out, &mut n, b"}");
        out
    }

    /// canonical 全长。
    pub fn canonical_len(&self) -> usize {
        br#"{"anim":,"theme":,"volume":}"#.len() + 1 + 1 + {
            let v = self.volume.min(1000);
            if v >= 1000 {
                4
            } else if v >= 100 {
                3
            } else if v >= 10 {
                2
            } else {
                1
            }
        }
    }
}

/// boot 文档解析（纯函数——canonical 子串精确匹配，SMOKE_MAGIC 同款
/// fail-closed 纪律；前缀/异字节一律不认）。
pub fn parse_boot(doc: &[u8]) -> BootMode {
    if contains(doc, br#""boot":"verbose""#) {
        BootMode::Verbose
    } else if contains(doc, br#""boot":"splash""#) {
        BootMode::Splash
    } else {
        if !doc.is_empty() {
            // 诊断经宿主绑定表发：调用方（启动器）绑的前缀就是 launcher，落盘的行与搬家前同字。
            diag("boot key unrecognized -- default splash");
        }
        BootMode::Splash
    }
}

/// `"key":digits` 数值扫描（纯函数——容忍键序/未知键/空白缺席，缺键
/// 保持默认；非数字值视同缺键）。值帽 `max` 钳域。
fn scan_u32(doc: &[u8], key: &[u8], max: u32) -> Option<u32> {
    let mut i = 0usize;
    while i + key.len() + 2 < doc.len() {
        // 逐位找 "key": 前缀（含引号对与冒号——近似键不误吞）。
        if doc[i] == b'"'
            && doc[i + 1..].starts_with(key)
            && doc[i + 1 + key.len()] == b'"'
            && doc[i + 2 + key.len()] == b':'
        {
            let mut j = i + 3 + key.len();
            let mut v: u32 = 0;
            let mut any = false;
            while j < doc.len() && doc[j].is_ascii_digit() {
                v = v.saturating_mul(10).saturating_add((doc[j] - b'0') as u32);
                any = true;
                j += 1;
            }
            if any {
                return Some(v.min(max));
            }
            i = j; // 值非数字 → 继续找下一处
        }
        i += 1;
    }
    None
}

/// 设置文档解析（纯函数——三键各自独立扫描，缺键/坏值保持默认）。
pub fn parse_settings(doc: &[u8]) -> Settings {
    let mut s = Settings::default();
    if let Some(v) = scan_u32(doc, b"anim", 1) {
        s.anim = v == 1;
    }
    if let Some(v) = scan_u32(doc, b"theme", 1) {
        s.dark = v == 1;
    }
    if let Some(v) = scan_u32(doc, b"volume", 1000) {
        s.volume = v;
    }
    if !doc.is_empty() && scan_u32(doc, b"anim", 1).is_none() {
        diag("settings unrecognized -- partial defaults");
    }
    s
}

/// 子串包含（字节窗扫描；两 canonical 形恒短）。
fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// boot canonical 两形字节精确（宿主对拍锚点：FAT 读回必须逐字节
    /// 等于这两串——波1 berry CLI 消费方按此对齐）。
    #[test]
    fn boot_canonical_bytes() {
        let m = BootMode::Verbose;
        let doc = &m.canonical()[..m.canonical_len()];
        assert_eq!(doc, br#"{"boot":"verbose"}"#);
        assert_eq!(doc.len(), 18);
        let m = BootMode::Splash;
        let doc = &m.canonical()[..m.canonical_len()];
        assert_eq!(doc, br#"{"boot":"splash"}"#);
        assert_eq!(doc.len(), 17);
    }

    /// boot 解析 fail-closed：canonical 两形互认；前缀/异字节/空文档
    /// 一律 Splash 默认。
    #[test]
    fn boot_parse_fail_closed() {
        assert_eq!(parse_boot(br#"{"boot":"verbose"}"#), BootMode::Verbose);
        assert_eq!(parse_boot(br#"{"boot":"splash"}"#), BootMode::Splash);
        assert_eq!(parse_boot(b""), BootMode::Splash);
        assert_eq!(parse_boot(br#"{"boot":"verb"#), BootMode::Splash);
        assert_eq!(parse_boot(br#"{"boot":"verboseX"}"#), BootMode::Splash);
        assert_eq!(parse_boot(br#"{"boot":"SPLASH"}"#), BootMode::Splash);
    }

    /// settings canonical 单形字节精确（键序字典序、无空白）。
    #[test]
    fn settings_canonical_bytes() {
        let s = Settings {
            volume: 500,
            anim: true,
            dark: false,
        };
        let doc = &s.canonical()[..s.canonical_len()];
        assert_eq!(doc, br#"{"anim":1,"theme":0,"volume":500}"#);
        let s = Settings {
            volume: 0,
            anim: false,
            dark: true,
        };
        let doc = &s.canonical()[..s.canonical_len()];
        assert_eq!(doc, br#"{"anim":0,"theme":1,"volume":0}"#);
        let s = Settings {
            volume: 1000,
            anim: true,
            dark: true,
        };
        let doc = &s.canonical()[..s.canonical_len()];
        assert_eq!(doc, br#"{"anim":1,"theme":1,"volume":1000}"#);
        let s = Settings {
            volume: 7,
            anim: false,
            dark: false,
        };
        let doc = &s.canonical()[..s.canonical_len()];
        assert_eq!(doc, br#"{"anim":0,"theme":0,"volume":7}"#);
    }

    /// 解析容忍面：canonical 回读全等；键序颠倒/未知键/缺键/坏值各自
    /// 独立存活（缺键保默认）。
    #[test]
    fn settings_parse_roundtrip_and_tolerance() {
        let s = Settings {
            volume: 730,
            anim: true,
            dark: false,
        };
        let doc = s.canonical();
        let back = parse_settings(&doc[..s.canonical_len()]);
        assert_eq!(back, s);
        // 键序颠倒 + 未知键。
        assert_eq!(
            parse_settings(br#"{"volume":9,"zz":1,"anim":0,"theme":1}"#),
            Settings {
                volume: 9,
                anim: false,
                dark: true
            }
        );
        // 缺键保默认（volume 默认 500）。
        let p = parse_settings(br#"{"anim":0}"#);
        assert_eq!((p.anim, p.dark, p.volume), (false, false, 500));
        // 坏值（非数字）= 缺键。
        let p = parse_settings(br#"{"volume":abc,"anim":1}"#);
        assert_eq!((p.volume, p.anim), (500, true));
        // 空文档 = 全默认。
        assert_eq!(parse_settings(b""), Settings::default());
        // 值域钳制。
        assert_eq!(parse_settings(br#"{"volume":99999}"#).volume, 1000);
    }

    /// 扫描器不误吞前缀近似键（引号必包）。
    #[test]
    fn scan_key_exact_quotes() {
        assert_eq!(
            scan_u32(br#"{"volumex":9,"volume":3}"#, b"volume", 1000),
            Some(3)
        );
        assert_eq!(scan_u32(br#"{"anim":1}"#, b"anim", 1), Some(1));
        assert_eq!(scan_u32(br#"{"animal":1}"#, b"anim", 1), None);
    }
}
