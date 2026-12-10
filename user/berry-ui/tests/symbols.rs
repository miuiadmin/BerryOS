//! 系统符号包的端到端钉板：装包之后，约定图标号的图标节点与悬浮按钮画出来的是包里的蒙版——
//! 位置带着墨迹框的偏移、颜色是节点的前景色；供件的蒙版盖得过包、包盖得过供件的像素面；图片
//! 节点不取包；坏包不装、原包留着。
//!
//! 期望值不取绘制面的中间量：位置按包里登记的墨迹框算，颜色按图形库的形状混合公式独立复算。

use berry_gfx::blend;
use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_ui::damage::RectI;
use berry_ui::desc::{ColProps, FabProps, IconProps, ImageProps, Props, RowProps, TextBuf};
use berry_ui::layout::CrossAlign;
use berry_ui::metrics::{Coverage, IconSource};
use berry_ui::pattern::icons;
use berry_ui::{NodeId, PackError, SymbolPack, UiMain, ViewKind, ViewSpec};

/// 在册的系统符号包（生成器的产物；设备上它由服务管理器映进进程，这里是同一份字节）。
const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");
/// 视口：宽放两枚 72 像素的图标，高放七行。
const W: u32 = 160;
const H: u32 = 72 * 7;
const STRIDE: usize = W as usize * 4;
const BG: [u8; 3] = [0x20, 0x30, 0x40];
const FG: Color = Color { r: 0xF0, g: 0xE0, b: 0xD0 };

/// 画完一帧，返回（帧缓冲，全部蒙版落笔 `(x, y, w, h, 首字节)`，图像命令条数）。
fn paint(ui: &mut UiMain) -> (Vec<u8>, Vec<(i32, i32, u32, u32, u8)>, usize) {
    ui.layout();
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let masks = dl
        .iter()
        .filter_map(|c| match c {
            Cmd::FillMask { mask, x, y, .. } => Some((*x, *y, mask.w, mask.h, mask.rows.first().copied().unwrap_or(0))),
            _ => None,
        })
        .collect();
    let images = dl.iter().filter(|c| matches!(c, Cmd::DrawImage { .. })).count();
    let d = TextureDesc::new(W as usize, H as usize, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = Vec::new();
    fb.resize(d.need_bytes(), 0);
    for y in 0..H as usize {
        for x in 0..W as usize {
            let o = y * STRIDE + x * 4;
            // 纹理字节序 B,G,R,X。
            fb[o] = BG[2];
            fb[o + 1] = BG[1];
            fb[o + 2] = BG[0];
        }
    }
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
    (fb, masks, images)
}

fn px(fb: &[u8], x: i32, y: i32) -> [u8; 3] {
    let o = y as usize * STRIDE + x as usize * 4;
    [fb[o + 2], fb[o + 1], fb[o]]
}

fn icon(id: u16, w: Option<u32>, h: Option<u32>) -> ViewSpec {
    ViewSpec { kind: ViewKind::Icon, key: 0, props: Props::Icon(IconProps { id, fg: FG, w, h }) }
}

fn fab(icon: u32) -> ViewSpec {
    ViewSpec { kind: ViewKind::Fab, key: 0, props: Props::Fab(FabProps { icon, extended_label: TextBuf::new(b"").unwrap(), on_tap: 0 }) }
}

fn with_pack(w: u32, h: u32) -> UiMain {
    let mut ui = UiMain::new(w, h);
    ui.set_symbol_pack(PACK).unwrap();
    ui
}

/// 挂到根上（根节点取一次再借出可变借用）。
fn add(ui: &mut UiMain, spec: ViewSpec) -> NodeId {
    let root = ui.root();
    ui.add(root, spec).unwrap()
}

fn col() -> ViewSpec {
    ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }) }
}

fn line() -> ViewSpec {
    ViewSpec { kind: ViewKind::Row, key: 0, props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }) }
}

/// 十三枚约定号。
const ALL: [u16; 13] = [
    icons::BACK, icons::CHECK, icons::ADD, icons::REFRESH, icons::HOME, icons::GRID, icons::SETTINGS,
    icons::STAR, icons::TRASH, icons::FLASH, icons::FLIP, icons::GLOBE, icons::STAR_OUTLINE,
];

#[test]
fn icon_nodes_draw_pack_masks_at_the_ink_box_offset() {
    let pack = SymbolPack::parse(PACK).unwrap();
    let mut ui = with_pack(W, H);
    let col = add(&mut ui, col());
    // 一行两枚（各 72 像素），共七行：第 i 枚在 (i % 2 × 72, i / 2 × 72)。
    let mut placed = Vec::new();
    for chunk in ALL.chunks(2) {
        let line = ui.add(col, line()).unwrap();
        for id in chunk {
            let n = ui.add(line, icon(*id, Some(72), Some(72))).unwrap();
            placed.push((*id, n));
        }
    }
    ui.layout();
    for (k, (id, n)) in placed.iter().enumerate() {
        assert_eq!(ui.bounds(*n).unwrap(), RectI::new((k % 2) as i32 * 72, (k / 2) as i32 * 72, 72, 72), "{id:#06x} 的方框");
    }
    let (fb, masks, images) = paint(&mut ui);
    assert_eq!(images, 0, "图标节点不走图像命令");
    assert_eq!(masks.len(), ALL.len(), "每个图标节点恰一条蒙版落笔");
    for (k, id) in ALL.iter().enumerate() {
        let cov = pack.coverage(*id, 72, 72).unwrap();
        let (nx, ny) = ((k % 2) as i32 * 72, (k / 2) as i32 * 72);
        let m = masks[k];
        assert_eq!((m.2, m.3), (cov.w, cov.h), "{id:#06x}：落笔的是包里的墨迹框");
        assert_eq!((m.0, m.1), (nx + cov.ox as i32, ny + cov.oy as i32), "{id:#06x}：落笔位置 = 方框左上 + 墨迹框偏移");
        assert_eq!(m.4, cov.rows[0], "{id:#06x}：落笔的字节就是包里的字节");
        // 颜色：墨迹框里第一颗全墨像素恰是前景色；第一颗过渡像素按形状混合公式复算（容差 1）。
        let full = cov.rows.iter().position(|&v| v == 255).unwrap_or_else(|| panic!("{id:#06x} 没有全墨像素"));
        let (fx, fy) = (nx + cov.ox as i32 + (full as u32 % cov.w) as i32, ny + cov.oy as i32 + (full as u32 / cov.w) as i32);
        assert_eq!(px(&fb, fx, fy), [FG.r, FG.g, FG.b], "{id:#06x}：全墨像素是前景色");
        let edge = cov.rows.iter().position(|&v| v > 0 && v < 255).unwrap_or_else(|| panic!("{id:#06x} 没有过渡像素"));
        let (ex, ey) = (nx + cov.ox as i32 + (edge as u32 % cov.w) as i32, ny + cov.oy as i32 + (edge as u32 / cov.w) as i32);
        let want = blend::solid(BG, [FG.r, FG.g, FG.b], cov.rows[edge]);
        let got = px(&fb, ex, ey);
        for c in 0..3 {
            assert!((got[c] as i32 - want[c] as i32).abs() <= 1, "{id:#06x}：过渡像素 ({ex},{ey}) 实得 {got:?} 应为 {want:?}");
        }
        // 请求方框的四角在墨迹框之外（墨迹框四边都留白）：都是底色。
        for (cx, cy) in [(nx, ny), (nx + 71, ny), (nx, ny + 71), (nx + 71, ny + 71)] {
            assert_eq!(px(&fb, cx, cy), BG, "{id:#06x}：方框四角在墨迹框外，不着墨");
        }
    }
}

#[test]
fn fab_draws_its_symbol_centered_and_falls_back_to_add() {
    let pack = SymbolPack::parse(PACK).unwrap();
    let mut ui = with_pack(W, W);
    let col = add(&mut ui, col());
    ui.add(col, fab(icons::BACK as u32)).unwrap();
    ui.add(col, fab(0x0777)).unwrap();
    ui.add(col, fab(icons::ADD as u32)).unwrap();
    let (fb, masks, _) = paint(&mut ui);
    assert_eq!(masks.len(), 3, "三个悬浮按钮各一条 24 像素的蒙版落笔");
    let back = pack.coverage(icons::BACK, 24, 24).unwrap();
    let add = pack.coverage(icons::ADD, 24, 24).unwrap();
    // 返回：图标在圆心居中，落笔位置 = 圆的左上 + (56−24)/2 + 墨迹框偏移。
    assert_eq!((masks[0].0, masks[0].1), (16 + back.ox as i32, 16 + back.oy as i32));
    assert_eq!((masks[0].2, masks[0].3), (back.w, back.h));
    // 不认识的号：退到包里的加号；写的就是加号：同一条。
    assert_eq!((masks[1].0, masks[1].1, masks[1].2, masks[1].3), (16 + add.ox as i32, 56 + 16 + add.oy as i32, add.w, add.h));
    assert_eq!((masks[2].0, masks[2].1, masks[2].2, masks[2].3), (16 + add.ox as i32, 2 * 56 + 16 + add.oy as i32, add.w, add.h));
    // 加号的中心像素（两笔交点）是悬浮按钮的着墨色；圆外左上角是底色。
    let cx = 16 + add.ox as i32 + (add.w / 2) as i32;
    let cy = 56 + 16 + add.oy as i32 + (add.h / 2) as i32;
    let at = px(&fb, cx, cy);
    assert_ne!(at, BG, "加号中心着墨了");
    assert_eq!(px(&fb, 2, 56 + 2), BG, "圆外不着墨");
}

#[test]
fn fab_without_pack_keeps_the_text_plus() {
    let mut ui = UiMain::new(W, W);
    add(&mut ui, fab(icons::BACK as u32));
    let (_, masks, _) = paint(&mut ui);
    assert!(masks.is_empty(), "没装包：悬浮按钮照旧画文字的加号，不走蒙版");
}

#[test]
fn pack_supplies_the_intrinsic_size_of_icon_nodes() {
    let mut with = with_pack(W, W);
    let n = add(&mut with, icon(icons::HOME, None, None));
    with.layout();
    assert_eq!(with.bounds(n).unwrap(), RectI::new(0, 0, 72, 72), "不写宽高的图标节点取包里最大一档");
    let (_, masks, _) = paint(&mut with);
    let cov = SymbolPack::parse(PACK).unwrap().coverage(icons::HOME, 72, 72).unwrap();
    assert_eq!(masks, vec![(cov.ox as i32, cov.oy as i32, cov.w, cov.h, cov.rows[0])], "不写宽高也画得出来：按排出来的方框取最大一档的蒙版");
    let mut without = UiMain::new(W, W);
    let n = add(&mut without, icon(icons::HOME, None, None));
    without.layout();
    assert_eq!(without.bounds(n).unwrap(), RectI::new(0, 0, 0, 0), "没装包也没有供件：零尺寸空绘");
}

/// 供件：像素面是一枚 72×72 的全不透明红图（给任何号）。
struct PixelSrc;
static RED: [u32; 72 * 72] = [0xFF00_0000; 72 * 72];
impl IconSource for PixelSrc {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((72, 72))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        Some(&RED)
    }
}
static PIXEL_SRC: PixelSrc = PixelSrc;

/// 供件：给任何号任何尺寸一张全 200 的整幅蒙版（盖过系统符号包）。
struct MaskSrc;
static MASK_ROWS: [u8; 72 * 72] = [200; 72 * 72];
impl IconSource for MaskSrc {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        Some((72, 72))
    }
    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        Some(&RED)
    }
    fn coverage(&self, _id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
        (w == 72 && h == 72).then_some(Coverage { ox: 0, oy: 0, w, h, rows: &MASK_ROWS })
    }
}
static MASK_SRC: MaskSrc = MaskSrc;

#[test]
fn source_masks_outrank_the_pack_and_the_pack_outranks_source_pixels() {
    let mut ui = with_pack(W, W);
    ui.set_icon_source(&PIXEL_SRC);
    let node = add(&mut ui, icon(icons::BACK, Some(72), Some(72)));
    ui.layout();
    assert_eq!(ui.bounds(node).unwrap(), RectI::new(0, 0, 72, 72));
    let (_, masks, images) = paint(&mut ui);
    assert_eq!(images, 0, "有包的时候供件的像素面让位");
    assert_eq!(masks.len(), 1);
    assert_eq!((masks[0].2, masks[0].3), (28, 48), "画的是包里返回符号的墨迹框");

    let mut ui = with_pack(W, W);
    ui.set_icon_source(&MASK_SRC);
    add(&mut ui, icon(icons::BACK, Some(72), Some(72)));
    let (fb, masks, images) = paint(&mut ui);
    assert_eq!((images, masks.len()), (0, 1));
    assert_eq!((masks[0].0, masks[0].1, masks[0].2, masks[0].3, masks[0].4), (0, 0, 72, 72, 200), "供件的蒙版盖过包");
    assert_eq!(px(&fb, 71, 71), blend::solid(BG, [FG.r, FG.g, FG.b], 200), "供件蒙版的四角也着墨");
}

#[test]
fn image_nodes_do_not_take_pack_symbols() {
    let mut ui = with_pack(W, W);
    add(
        &mut ui,
        ViewSpec { kind: ViewKind::Image, key: 0, props: Props::Image(ImageProps { res: icons::BACK, w: Some(72), h: Some(72) }) },
    );
    let (fb, masks, images) = paint(&mut ui);
    assert_eq!((images, masks.len()), (0, 0), "图片节点的资源号不进系统符号表");
    assert_eq!(px(&fb, 36, 36), BG);
}

#[test]
fn a_broken_pack_is_rejected_and_the_installed_one_stays() {
    let mut ui = UiMain::new(W, W);
    assert!(ui.symbol_pack().is_none());
    assert_eq!(ui.set_symbol_pack(b"not a pack at all"), Err(PackError::Header));
    assert!(ui.symbol_pack().is_none(), "坏包不装");
    ui.set_symbol_pack(PACK).unwrap();
    let before = ui.symbol_pack();
    // 魔数对、版本不对的包（头 16 字节：BYMS、版本 2、头长 16、条数 39）。
    static BAD_VERSION: &[u8] = b"BYMS\x02\x00\x10\x00\x27\x00\x00\x00\x00\x00\x00";
    assert_eq!(ui.set_symbol_pack(BAD_VERSION), Err(PackError::Header), "版本不对：不装");
    assert_eq!(ui.symbol_pack(), before, "原包留着");
    assert_eq!(before.map(|p| p.entries()), Some(39));
    // 截掉一个字节：总长对不上——解析面同一道门。
    assert_eq!(SymbolPack::parse(&PACK[..PACK.len() - 1]), Err(PackError::Header));
}

/// 文档承诺「换装后重测生效——宿主接着调一次 `Ui::layout()`」：已经布局过的树，装上包
/// 再布局一次，不写宽高的图标节点要拿到包给的内在尺寸（它后面的兄弟跟着挪位）；
/// 装包那一刻整帧重画（图标此刻才画得出来）。
#[test]
fn installing_the_pack_remeasures_icons_on_the_next_layout() {
    let pack = SymbolPack::parse(PACK).unwrap();
    assert_eq!(pack.intrinsic(icons::HOME), Some((72, 72)), "包里给主页号出的最大一档");
    let mut ui = UiMain::new(W, H);
    let row = add(&mut ui, line());
    let auto_sized = ui.add(row, icon(icons::HOME, None, None)).unwrap();
    let sized = ui.add(row, icon(icons::ADD, Some(24), Some(24))).unwrap();
    ui.layout();
    assert_eq!(ui.bounds(auto_sized).unwrap(), RectI::new(0, 0, 0, 0), "没装包：不写宽高的图标没有内在尺寸");
    assert_eq!(ui.bounds(sized).unwrap().x, 0, "没装包：后面的兄弟贴着行首");
    ui.drain_damage();

    ui.set_symbol_pack(PACK).unwrap();
    assert!(ui.damage().full, "装包要置整帧重画");
    let stat = ui.layout();
    assert_eq!(ui.bounds(auto_sized).unwrap(), RectI::new(0, 0, 72, 72), "装包后重测：图标拿到包给的尺寸");
    assert_eq!(ui.bounds(sized).unwrap().x, 72, "后面的兄弟跟着挪位");
    assert!(stat.measured >= 2 && stat.placed >= 2, "装包后的那一次布局要真的重测重摆：{stat:?}");
    // 坏包不装：树不动、不置脏（与上一条「原包留着」同一面）。
    ui.drain_damage();
    let before = ui.bounds(auto_sized).unwrap();
    assert_eq!(ui.set_symbol_pack(b"not a pack at all"), Err(PackError::Header));
    assert!(!ui.damage().full, "坏包被拒：不置整帧重画");
    assert_eq!(ui.bounds(auto_sized).unwrap(), before, "坏包被拒：节点界不动");
}
