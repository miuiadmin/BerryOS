//! 图标像素契约的端到端钉板。三种像素面各一条：
//! - 供件说「像素是预乘的」——画走预乘合成臂（`ImageSrc::PremulArgb` 与
//!   `PremulScaledArgb`），带透明度的像素按 SrcOver 合到目标；
//! - 没说——像素按一位透明键画（`Argb` 与 `ScaledArgb`，透明度非零即不透明
//!   覆盖）；
//! - 供件给了这个尺寸的覆盖率蒙版（符号图标）——前景色着墨，一条 `FillMask`；
//!   请求的尺寸没有蒙版就落回像素面。
//!
//! 期望值逐像素独立复算，不取绘制面的中间量。

use berry_gfx::blend;
use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_ui::damage::RectI;
use berry_ui::desc::{IconProps, Props, RowProps};
use berry_ui::metrics::{Coverage, IconSource};
use berry_ui::{UiMain, ViewKind, ViewSpec};

const W: usize = 16;
const H: usize = 16;
const STRIDE: usize = 64;
const BG: u8 = 0xEE;

/// 2×2 四像素：半透红（已预乘）、不透明蓝、全透明、不透明绿。
static PREMUL_PX: [u32; 4] = [0x8080_0000, 0xFF00_00FF, 0, 0xFF00_FF00];
/// 同布局的一位透明键面：半透绿（直通）、不透明蓝、带色的全透明、不透明绿。
static KEYED_PX: [u32; 4] = [0x8000_FF00, 0xFF00_00FF, 0x0000_00FF, 0xFF00_FF00];

struct Src {
    premul: bool,
}

static PREMUL_SRC: Src = Src { premul: true };
static KEYED_SRC: Src = Src { premul: false };

impl IconSource for Src {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((2, 2))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        Some(if self.premul { &PREMUL_PX } else { &KEYED_PX })
    }
    fn premultiplied(&self, _id: u16) -> bool {
        self.premul
    }
}

/// 一帧：一行里一枚图标（`w`×`h`；`None` = 源尺寸），左上角贴视口 `(0, 0)`。
/// 返回（帧缓冲，图像命令的来源变体名，按发射序）。
fn render(src: &'static dyn IconSource, w: Option<u32>, h: Option<u32>) -> (Vec<u8>, Vec<String>) {
    let mut ui = UiMain::new(W as u32, H as u32);
    ui.set_icon_source(src);
    let root = ui.root();
    let row = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }),
            },
        )
        .unwrap();
    let icon = ui
        .add(
            row,
            ViewSpec {
                kind: ViewKind::Icon,
                key: 0,
                props: Props::Icon(IconProps { id: 7, fg: Color { r: 0, g: 0, b: 0 }, w, h }),
            },
        )
        .unwrap();
    ui.layout();
    let want = (w.unwrap_or(2), h.unwrap_or(2));
    assert_eq!(ui.bounds(icon).unwrap(), RectI::new(0, 0, want.0 as i32, want.1 as i32), "图标贴视口左上、恰请求尺寸");
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let d = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![BG; d.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
    let srcs = draw_sources(&dl);
    (fb, srcs)
}

/// `fb[x][y]` 读成 `0x00RRGGBB`（纹理字节序 B,G,R,X）。
fn px(fb: &[u8], x: usize, y: usize) -> u32 {
    let o = y * STRIDE + x * 4;
    u32::from_le_bytes([fb[o], fb[o + 1], fb[o + 2], 0])
}

fn word(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// 独立复算的 SrcOver：预乘像素 `(p, a)` 合到纯色底 `BG`。
fn over(p: [u8; 3], a: u8) -> u32 {
    let mixed = blend::premul([BG; 3], p, a);
    word(mixed[0], mixed[1], mixed[2])
}

fn draw_sources(dl: &berry_gfx::cmd::DisplayList) -> Vec<String> {
    dl.iter()
        .filter_map(|c| match c {
            Cmd::DrawImage { src, .. } => Some(format!("{src:?}")),
            Cmd::FillMask { mask, color, blend, .. } => {
                Some(format!("FillMask {}x{} {:?} {:?}", mask.w, mask.h, color, blend))
            }
            _ => None,
        })
        .collect()
}

// ---------- 符号面：覆盖率蒙版 ----------

/// 符号供件：2×2 蒙版 [全墨, 半墨, 空, 全墨]，只在恰等 2×2 时给；像素面
/// 是四位全不透明红的兜底。
struct SymbolSrc;

static SYM_ROWS: [u8; 4] = [255, 128, 0, 255];
static SYM_PX: [u32; 4] = [0xFFFF_0000; 4];
static SYMBOL_SRC: SymbolSrc = SymbolSrc;
static SYMBOL_SRC_NO_PX: SymbolSrcNoPx = SymbolSrcNoPx;

/// 只有蒙版、没有像素面的符号供件（真符号 id 的形态）。
struct SymbolSrcNoPx;

impl IconSource for SymbolSrc {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((2, 2))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        Some(&SYM_PX)
    }
    fn coverage(&self, _id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
        (w == 2 && h == 2).then_some(Coverage { ox: 0, oy: 0, w, h, rows: &SYM_ROWS })
    }
}

impl IconSource for SymbolSrcNoPx {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((2, 2))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        None
    }
    fn coverage(&self, _id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
        (w == 2 && h == 2).then_some(Coverage { ox: 0, oy: 0, w, h, rows: &SYM_ROWS })
    }
}

const INK: Color = Color { r: 0x10, g: 0x20, b: 0xFF };

/// 符号专用的一帧（前景色 [`INK`]；其余同 [`render`]）。
fn render_symbol(src: &'static dyn IconSource, w: Option<u32>, h: Option<u32>) -> (Vec<u8>, Vec<String>) {
    let mut ui = UiMain::new(W as u32, H as u32);
    ui.set_icon_source(src);
    let root = ui.root();
    let row = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }),
            },
        )
        .unwrap();
    let icon = ui
        .add(
            row,
            ViewSpec { kind: ViewKind::Icon, key: 0, props: Props::Icon(IconProps { id: 7, fg: INK, w, h }) },
        )
        .unwrap();
    ui.layout();
    let want = (w.unwrap_or(2), h.unwrap_or(2));
    assert_eq!(ui.bounds(icon).unwrap(), RectI::new(0, 0, want.0 as i32, want.1 as i32));
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let d = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![BG; d.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
    let srcs = draw_sources(&dl);
    (fb, srcs)
}

fn ink_word(cov: u8) -> u32 {
    let mixed = blend::solid([BG; 3], [INK.r, INK.g, INK.b], cov);
    word(mixed[0], mixed[1], mixed[2])
}

#[test]
fn symbol_coverage_is_tinted_with_fg_by_fill_mask() {
    let (fb, srcs) = render_symbol(&SYMBOL_SRC_NO_PX, None, None);
    assert_eq!(srcs.len(), 1, "一枚符号一条 FillMask：{srcs:?}");
    assert!(srcs[0].starts_with("FillMask 2x2"), "走蒙版不走像素面：{}", srcs[0]);
    assert!(srcs[0].contains("Shape"), "形状混合：{}", srcs[0]);
    // 前景色着墨：全墨 = 前景色、半墨 = 前景色按覆盖率合到目标、空 = 不写。
    assert_eq!(px(&fb, 0, 0), word(0x10, 0x20, 0xFF), "全墨像素是前景色");
    assert_eq!(px(&fb, 1, 0), ink_word(128), "半墨像素按覆盖率合到目标");
    assert_eq!(px(&fb, 0, 1), word(BG, BG, BG), "空像素不写");
    assert_eq!(px(&fb, 1, 1), word(0x10, 0x20, 0xFF));
    assert_eq!(px(&fb, 2, 0), word(BG, BG, BG), "符号区外未触");
}

#[test]
fn symbol_coverage_wins_over_pixels_at_matching_size() {
    let (fb, srcs) = render_symbol(&SYMBOL_SRC, Some(2), Some(2));
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("FillMask 2x2"), "恰等尺寸有蒙版就不画像素面：{}", srcs[0]);
    assert_eq!(px(&fb, 0, 0), word(0x10, 0x20, 0xFF), "是前景色，不是像素面的红");
}

#[test]
fn symbol_without_mask_at_requested_size_falls_back_to_pixels() {
    let (fb, srcs) = render_symbol(&SYMBOL_SRC, Some(4), Some(4));
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::ScaledArgb"), "这个尺寸没有蒙版：落回像素面：{}", srcs[0]);
    assert_eq!(px(&fb, 0, 0), word(0xFF, 0x00, 0x00), "像素面的红");
}

#[test]
fn premultiplied_source_1to1_blends_by_src_over() {
    let (fb, srcs) = render(&PREMUL_SRC, None, None);
    assert_eq!(srcs.len(), 1, "一枚图标一条 DrawImage");
    assert!(srcs[0].starts_with("ImageSrc::PremulArgb"), "走预乘合成臂：{}", srcs[0]);
    // 半透红（A=0x80）合到底色上——既不是底色，也不是不透明覆盖。
    assert_eq!(px(&fb, 0, 0), over([0x80, 0x00, 0x00], 0x80), "半透像素按 SrcOver 合到目标");
    assert_ne!(px(&fb, 0, 0), word(BG, BG, BG), "半透像素留下了可见的墨");
    assert_ne!(px(&fb, 0, 0), word(0xFF, 0x00, 0x00), "不再是不透明覆盖");
    assert_eq!(px(&fb, 1, 0), word(0x00, 0x00, 0xFF), "不透明蓝直写");
    assert_eq!(px(&fb, 0, 1), word(BG, BG, BG), "全透明像素不写，底穿透");
    assert_eq!(px(&fb, 1, 1), word(0x00, 0xFF, 0x00), "不透明绿直写");
    assert_eq!(px(&fb, 2, 0), word(BG, BG, BG), "图标区外未触");
    assert_eq!(px(&fb, 0, 2), word(BG, BG, BG), "图标区外未触");
}

#[test]
fn keyed_source_1to1_keeps_one_bit_alpha() {
    let (fb, srcs) = render(&KEYED_SRC, None, None);
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::Argb"), "没说预乘就走原臂：{}", srcs[0]);
    assert_eq!(px(&fb, 0, 0), word(0x00, 0xFF, 0x00), "一位透明键：透明度非零即不透明覆盖（历史口径不变）");
    assert_eq!(px(&fb, 1, 0), word(0x00, 0x00, 0xFF));
    assert_eq!(px(&fb, 0, 1), word(BG, BG, BG), "透明键：底穿透");
    assert_eq!(px(&fb, 1, 1), word(0x00, 0xFF, 0x00));
}

#[test]
fn premultiplied_source_scales_in_premultiplied_domain() {
    let (fb, srcs) = render(&PREMUL_SRC, Some(4), Some(4));
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::PremulScaledArgb"), "缩放走带透明度的滤波：{}", srcs[0]);
    // 2→4 放大：目标像素中心落在源坐标 0.25、0.75、1.25、1.75——首末两列
    // 夹到边缘像素中心，中间两列是 3:1 与 1:3 的线性插值（权重在预乘域里取）。
    // (3·首 + 次 + 2) / 4，四舍五入。
    let mix = |a: u32, b: u32, sh: u32| -> u8 { ((((a >> sh) & 0xFF) * 3 + ((b >> sh) & 0xFF) + 2) / 4) as u8 };
    let (p0, p1) = (PREMUL_PX[0], PREMUL_PX[1]);
    assert_eq!([mix(p0, p1, 24), mix(p0, p1, 16), mix(p0, p1, 8), mix(p0, p1, 0)], [160, 96, 0, 64], "插值本身：预乘通道按权重平均");
    assert_eq!([mix(p1, p0, 24), mix(p1, p0, 16), mix(p1, p0, 8), mix(p1, p0, 0)], [223, 32, 0, 191]);
    assert_eq!(px(&fb, 0, 0), over([0x80, 0x00, 0x00], 0x80), "首列 = 源像素（夹边）");
    assert_eq!(px(&fb, 1, 0), over([96, 0, 64], 160), "第二列 = 插值像素合到目标");
    assert_eq!(px(&fb, 2, 0), over([32, 0, 191], 223), "第三列 = 反向插值");
    assert_eq!(px(&fb, 3, 0), word(0x00, 0x00, 0xFF), "末列 = 源像素（夹边）");
    assert_eq!(px(&fb, 4, 0), word(BG, BG, BG), "缩放后区外未触");
    assert_eq!(px(&fb, 0, 4), word(BG, BG, BG), "缩放后区外未触");
}

#[test]
fn keyed_source_scales_with_nearest_arm() {
    let (_fb, srcs) = render(&KEYED_SRC, Some(4), Some(4));
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::ScaledArgb"), "没说预乘：缩放臂不变：{}", srcs[0]);
}

/// 单轴定尺寸：只写宽（或只写高）时，另一轴取源尺寸、落笔须按 (tw, th) 缩放——
/// 与布局 `icon_dims` 和蒙版路同口径（旧实现把任一轴 None 视为不缩放，画出的尺寸与布局失配）。
#[test]
fn one_axis_size_scales_that_axis_and_keeps_the_other() {
    // 预乘 2×2 源，只写宽 4（高 None → 2）：宽撑到 4、高保 2。
    let (fb, srcs) = render(&PREMUL_SRC, Some(4), None);
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::PremulScaledArgb"), "只写宽也要走缩放臂：{}", srcs[0]);
    assert_eq!(px(&fb, 0, 0), over([0x80, 0x00, 0x00], 0x80), "左沿仍取首列源像素");
    assert_eq!(px(&fb, 3, 0), word(0x00, 0x00, 0xFF), "右沿 x=3 拿到蓝（宽确为 4）");
    assert_eq!(px(&fb, 4, 0), word(BG, BG, BG), "宽外未触");
    assert_eq!(px(&fb, 3, 1), word(0x00, 0xFF, 0x00), "末行 y=1 拿到绿");
    assert_eq!(px(&fb, 3, 2), word(BG, BG, BG), "高保 2，y=2 未触");

    // 一位透明键 2×2 源，只写高 4（宽 None → 2）：宽保 2、高撑到 4。
    let (fb, srcs) = render(&KEYED_SRC, None, Some(4));
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::ScaledArgb"), "只写高也要走缩放臂：{}", srcs[0]);
    assert_eq!(px(&fb, 1, 0), word(0x00, 0x00, 0xFF));
    assert_eq!(px(&fb, 1, 3), word(0x00, 0xFF, 0x00), "下沿 y=3 拿到绿（高确为 4）");
    assert_eq!(px(&fb, 1, 4), word(BG, BG, BG), "高外未触");
    assert_eq!(px(&fb, 2, 0), word(BG, BG, BG), "宽保 2，x=2 未触");

    // 只写一轴且恰等于源尺寸：走 1:1 非缩放快径。
    let (_fb, srcs) = render(&PREMUL_SRC, Some(2), None);
    assert_eq!(srcs.len(), 1);
    assert!(srcs[0].starts_with("ImageSrc::PremulArgb"), "恰等源尺寸走 1:1 臂：{}", srcs[0]);
}

/// 空源尺寸供件（0×0、空切片）：合法空绘，不可发零源缩放命令。
struct ZeroSrc;
static ZERO_SRC: ZeroSrc = ZeroSrc;
impl IconSource for ZeroSrc {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((0, 0))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        Some(&[])
    }
}

/// 零目标尺寸（`Some(0)`，含 `set_props` 改零后尚未重排直接落笔）或零源尺寸合法空绘：
/// 不录 `DrawImage`，不让 `Queue::submit` 整帧拒收。
#[test]
fn zero_target_or_source_dimension_emits_no_command_and_does_not_fail_submit() {
    // 1. 正常先排后画：零目标尺寸空绘。
    for (src, w, h) in [
        (&PREMUL_SRC as &'static dyn IconSource, Some(0), Some(4)),
        (&PREMUL_SRC, Some(4), Some(0)),
        (&KEYED_SRC, Some(0), None),
        (&KEYED_SRC, None, Some(0)),
        (&SYMBOL_SRC, Some(0), Some(4)),
    ] {
        let (fb, srcs) = render(src, w, h);
        assert!(srcs.is_empty(), "零目标尺寸 ({w:?}, {h:?}) 须空绘：{srcs:?}");
        assert!(fb.iter().all(|&b| b == BG), "零目标尺寸不得落笔");
    }

    // 2. 先按 2×2 排好（节点界非空，不进剔除），再 set_props 改单轴为 Some(0) 直接落笔：
    //    emit_image 仍须早退，不可发 dw==0 / dh==0 的缩放命令炸 Queue::submit。
    for (w, h) in [(Some(0), Some(4)), (Some(4), Some(0))] {
        let mut ui = UiMain::new(W as u32, H as u32);
        ui.set_icon_source(&PREMUL_SRC);
        let root = ui.root();
        let node = ui
            .add(
                root,
                ViewSpec {
                    kind: ViewKind::Icon,
                    key: 0,
                    props: Props::Icon(IconProps { id: 7, fg: Color { r: 0, g: 0, b: 0 }, w: Some(2), h: Some(2) }),
                },
            )
            .unwrap();
        ui.layout();
        ui.set_props(node, Props::Icon(IconProps { id: 7, fg: Color { r: 0, g: 0, b: 0 }, w, h })).unwrap();
        ui.wake(0);
        let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
        let mut enc = CommandEncoder::new();
        ui.paint(&mut scr, &mut enc);
        let dl = enc.finish();
        assert!(draw_sources(&dl).is_empty(), "重排前零目标尺寸 ({w:?}, {h:?}) 须空绘");
        let d = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
        let mut fb = vec![BG; d.need_bytes()];
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert!(fb.iter().all(|&b| b == BG));
    }

    // 3. 零源尺寸配非零显式宽高：同样空绘，不因 sw==0/sh==0 让 Queue::submit 整帧拒收。
    let mut ui = UiMain::new(W as u32, H as u32);
    ui.set_icon_source(&ZERO_SRC);
    let root = ui.root();
    ui.add(
        root,
        ViewSpec {
            kind: ViewKind::Icon,
            key: 0,
            props: Props::Icon(IconProps { id: 7, fg: Color { r: 0, g: 0, b: 0 }, w: Some(4), h: Some(4) }),
        },
    )
    .unwrap();
    ui.layout();
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    assert!(draw_sources(&dl).is_empty(), "零源尺寸须空绘");
    let d = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![BG; d.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
    assert!(fb.iter().all(|&b| b == BG));
}
