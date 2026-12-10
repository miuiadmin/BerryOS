//! navkeys —— 导航键的键格与按压面（2026-12-05，开关动效一线）。
//!
//! 一枚导航键是一枚叠层格（Stack）里的两枚同位同大的 Icon：下面是按压面，上面是符号。按压面平时是
//! 「空」符号（[`icons::NAV_BLANK`]——登记在册、覆盖率全零，什么都不画），按下换成四分之一墨的圆
//! （[`icons::NAV_RIPPLE`]），符号翻深色；抬起撤回。两枚节点的尺寸从头到尾不变。
//!
//! 两条上机实抓来的规矩：
//!
//! - **格必须是 Stack，不能是 Pad**。Pad 的内在高是子高之和：垫进第二枚与键面同高的节点，格就高了
//!   一倍，在导航带里垂直居中之后两枚节点一起上移半个键面（返回键顶到了坞的下面）。
//! - **节点尺寸不能变**。前台态下启动器只出带内帧、按节点界标脏；尺寸从 0 撑到键面大的那一拍，脏框
//!   落在键面上方，墨写进了别处、松手后没人重画（返回键上方留一条深色横杠）。

use berry_gfx::cmd::Color;
use berry_ui::desc::{IconProps, Props, StackAlign, StackProps, ViewKind, ViewSpec};
use berry_ui::{NodeId, Ui, UiError, ROLE_BUTTON};

use crate::icons;

/// 按压圆的前景色：桌面态下是四分之一的这种颜色叠在壁纸上（浅色的一层薄雾）。前台态下系统墨只有
/// 一种颜色，圆是四分之一的墨、颜色由墨色定，这个值用不上。
pub const PRESS_BG: Color = Color { r: 0xF4, g: 0xF6, b: 0xFA };
/// 按下时的符号色（翻深色；前台态下同上用不上）。
pub const GLYPH_PRESSED: Color = Color { r: 0x1C, g: 0x1E, b: 0x22 };

/// 一枚建好的导航键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavKey {
    /// 符号节点——命中、无障碍与点击事件都认它。
    pub glyph: NodeId,
    /// 按压面节点（符号之下）。
    pub face: NodeId,
    /// 符号的资源号。
    pub icon: u16,
    /// 键面边长（像素）。
    pub key_px: u32,
}

fn glyph_color() -> Color {
    let [r, g, b] = icons::NAV_GLYPH_RGB;
    Color { r, g, b }
}

fn icon_spec(id: u16, fg: Color, px: u32) -> ViewSpec {
    ViewSpec { kind: ViewKind::Icon, key: 0, props: Props::Icon(IconProps { id, fg, w: Some(px), h: Some(px) }) }
}

/// 建一枚键：`parent` 下挂叠层格，格里 [按压面（空符号）, 符号]。`key_px` 是键面边长（两枚节点同大）。
/// Err = 容量违例，调用方收口。
pub fn build<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    icon: u16,
    key_px: u32,
    label: &[u8],
) -> Result<NavKey, UiError> {
    let cell = ui.add(
        parent,
        ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) },
    )?;
    let face = ui.add(cell, icon_spec(icons::NAV_BLANK, PRESS_BG, key_px))?;
    let glyph = ui.add(cell, icon_spec(icon, glyph_color(), key_px))?;
    ui.set_a11y(glyph, ROLE_BUTTON, label)?;
    Ok(NavKey { glyph, face, icon, key_px })
}

/// 按下或抬起：按压面换成圆或空符号，符号翻深色或还原。两枚节点的尺寸不动。
pub fn set_pressed<const N: usize>(ui: &mut Ui<N>, key: NavKey, pressed: bool) -> Result<(), UiError> {
    ui.set_props(key.face, icon_spec(if pressed { icons::NAV_RIPPLE } else { icons::NAV_BLANK }, PRESS_BG, key.key_px).props)?;
    ui.set_props(key.glyph, icon_spec(key.icon, if pressed { GLYPH_PRESSED } else { glyph_color() }, key.key_px).props)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_gfx::cmd::{CommandEncoder, GlyphPos};
    use berry_gfx::color::{TextureDesc, TextureFormat};
    use berry_gfx::pass::PassDescriptor;
    use berry_gfx::queue::Queue;
    use berry_ui::UiMain;

    /// 键格在导航带里的界：两枚节点同位同大、格高恰是键面——按下、抬起前后都不动。
    #[test]
    fn key_cell_keeps_both_nodes_in_place_across_a_press() {
        let mut ui = UiMain::new(1088, 1920);
        ui.set_icon_source(icons::icon_source());
        let root = ui.root();
        let bar = ui
            .add(
                root,
                ViewSpec {
                    kind: ViewKind::Row,
                    key: 0,
                    props: Props::Row(berry_ui::desc::RowProps { gap: 0, w: Some(288), h: Some(135), cross: berry_ui::layout::CrossAlign::Center }),
                },
            )
            .unwrap();
        ui.set_offset(bar, 400, 1785).unwrap();
        let key = build(&mut ui, bar, icons::NAV_BACK, 96, b"back").unwrap();
        ui.layout();
        let expect = (400, 1804, 96, 96);
        for pressed in [false, true, false] {
            if pressed {
                set_pressed(&mut ui, key, true).unwrap();
            } else {
                set_pressed(&mut ui, key, false).unwrap();
            }
            ui.layout();
            for n in [key.face, key.glyph] {
                let b = ui.bounds(n).unwrap();
                assert_eq!((b.x, b.y, b.w, b.h), expect, "pressed={pressed}");
            }
        }
    }

    /// 落到像素上：松手时键面里符号之外的一点是底色；按下时它向按压圆的前景色挪了四分之一；再松手还原。
    #[test]
    fn press_face_inks_a_quarter_and_releases_clean() {
        let (w, h) = (300u32, 300u32);
        let bg = (10u8, 20u8, 30u8);
        let mut ui = UiMain::new(w, h);
        ui.set_icon_source(icons::icon_source());
        let root = ui.root();
        let key = build(&mut ui, root, icons::NAV_HOME, 96, b"home").unwrap();
        ui.set_offset(key.glyph, 0, 0).unwrap();
        ui.set_offset(key.face, 0, 0).unwrap();
        let _ = ui.set_offset(root, 52, 52);
        ui.layout();
        let mut fb = vec![0u8; (w * h * 4) as usize];
        let desc = TextureDesc::new(w as usize, h as usize, (w * 4) as usize, TextureFormat::Rgbx).unwrap();
        let mut frame = |ui: &mut UiMain| {
            let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 16];
            let mut enc = CommandEncoder::new();
            let _ = ui.render_frame(0, &mut scr, &mut enc);
            let dl = enc.finish();
            Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(bg.0, bg.1, bg.2)).unwrap();
            // 键面内、主页键圆环之外的一点：圆环外沿半径 42（66 画布上的 29 换到 96 画布），按压圆半径 47——
            // 取离圆心 (32, 32) 的一点（斜向距离 45）。
            let (x, y) = (52 + 48 + 32, 52 + 48 + 32);
            let i = ((y * w + x) * 4) as usize;
            // 面是 XRGB8888 小端：字节序 (蓝, 绿, 红)。
            (fb[i], fb[i + 1], fb[i + 2])
        };
        let bg_bgr = (bg.2, bg.1, bg.0);
        let released = frame(&mut ui);
        assert_eq!(released, bg_bgr, "released: nothing is drawn");
        set_pressed(&mut ui, key, true).unwrap();
        let pressed = frame(&mut ui);
        let want = |c: u8, p: u8| c + ((p as u16 - c as u16 + 2) / 4) as u8;
        assert_eq!(
            pressed,
            (want(bg.2, PRESS_BG.b), want(bg.1, PRESS_BG.g), want(bg.0, PRESS_BG.r)),
            "a quarter of the way to the press colour"
        );
        set_pressed(&mut ui, key, false).unwrap();
        assert_eq!(frame(&mut ui), bg_bgr, "released again: back to the background");
    }
}
