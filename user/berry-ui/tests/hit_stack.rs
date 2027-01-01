//! Stack 叠放的 Z 序命中——尾部 = 最上。钉死 `hit_walk` 的倒序遍历（G3 刀 3 时误报
//! 过一次"返容器"——其实是场景里另一个空 Stack 盖在上面；这里用干净场景钉住正常行为）。
use berry_gfx::cmd::Color;
use berry_ui::desc::{Props, RectProps, StackAlign, StackProps, ViewKind, ViewSpec};
use berry_ui::sdk::Ui;

fn rect(key: u64, w: Option<u32>, h: u32) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key, props: Props::Rect(RectProps { w, h: Some(h), radius: 0, bg: Color { r: 1, g: 2, b: 3 } }) }
}

#[test]
fn stack_tail_child_is_topmost_for_hit() {
    let mut ui = Ui::<8>::new(100, 100);
    let root = ui.root();
    let st = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let r1 = ui.add(st, rect(1, Some(50), 50)).unwrap();
    let r2 = ui.add(st, rect(2, Some(50), 50)).unwrap();
    ui.layout();
    assert_eq!(ui.node_at(25, 25), Some(r2), "叠放处命中尾部 r2");
    assert_eq!(ui.node_at(75, 75), Some(st), "叠放外命中容器自身");
    // 尾部换人：r1 移到尾 → r1 在上
    ui.reparent(r1, st).unwrap();
    ui.layout();
    assert_eq!(ui.node_at(25, 25), Some(r1), "reparent 到尾后 r1 在上");
}

#[test]
fn root_stacks_children_so_later_sibling_wins() {
    let mut ui = Ui::<8>::new(100, 100);
    let root = ui.root();
    let a = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let b = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let _r = ui.add(a, rect(1, Some(50), 50)).unwrap();
    ui.layout();
    // b（后加、空）盖在 a 上——命中的是 b 不是 a 的子。这是 Root 叠放的正确语义。
    assert_eq!(ui.node_at(25, 25), Some(b), "root 下后加的 Stack 盖住先加的");
}
