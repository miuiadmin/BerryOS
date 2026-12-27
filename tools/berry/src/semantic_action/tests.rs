//! Host receivers, not a launcher or a guest. Rebind the selected P0 id to
//! the actual retained handle from this dump, never a numeric NodeId cast.
use super::*;
use berry_ui::desc::{InputKind, InputProps, Props};
use berry_ui::sem::{encode_a11y_region, A11yRegion, A11Y_REGION_LEN};
use berry_ui::swipe::SwipePager;
use berry_ui::{NodeId, TextBuf, Ui, ViewKind, ViewSpec};

fn fixture(ui: &Ui<16>, target: NodeId, action: Action) -> (Request, Context, Vec<u8>) {
    let mut records = [A11yRegion {
        node_id: 0,
        parent_id: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        role: 0,
        actions: 0,
        state: 0,
        label_len: 0,
        label: [0; A11Y_LABEL_MAX],
    }];
    let mut frame = vec![0; 8 + A11Y_REGION_LEN];
    frame[..8].copy_from_slice(&41u64.to_le_bytes());
    assert_eq!(
        ui.dump_a11y_snapshot(&mut records, &mut frame[8..]),
        Ok(A11Y_REGION_LEN)
    );
    assert_eq!(ui.a11y_iter().next().unwrap().node, target);
    let node = &mut records[0];
    let capability = if let Some(input) = ui.text_input_state(target) {
        // Host fixture of the search projection. The generic dump advertises
        // Activate only; it must not be interpreted as granting either action.
        assert!(input.focused);
        node.actions = A11Y_ACTION_FOCUS | A11Y_ACTION_TEXT_EDIT;
        node.state |= A11Y_STATE_FOCUSED;
        encode_a11y_region(&mut frame[8..], node).unwrap();
        "text-edit"
    } else {
        "swipe"
    };
    let node_id = NonZeroU32::new(node.node_id).unwrap();
    let request = Request {
        schema: "berry.semantic-action.v1".into(),
        seq: NonZeroU32::new(4).unwrap(),
        frame_id: NonZeroU64::new(41).unwrap(),
        node_id,
        action,
    };
    let context = Context {
        schema: "berry.semantic-action-context.v1".into(),
        form: "desktop".into(),
        screen_on: true,
        production: false,
        gui8: true,
        frame_sha256: sha256_hex(&frame),
        node_id,
        capability: capability.into(),
    };
    (request, context, frame)
}

#[test]
fn input_commits_one_whole_value_to_the_focused_control() {
    let mut ui = Ui::<16>::new(320, 140);
    let root = ui.root();
    let editor = ui
        .add(
            root,
            ViewSpec {
                key: 0,
                kind: ViewKind::Input,
                props: Props::Input(InputProps {
                    placeholder: TextBuf::new(b"Search").unwrap(),
                    max_len: 32,
                    input_kind: InputKind::Text,
                }),
            },
        )
        .unwrap();
    ui.set_a11y(editor, A11Y_ROLE_TEXT, b"Search").unwrap();
    ui.set_input_text(editor, b"old").unwrap();
    ui.set_focus(Some(editor)).unwrap();
    ui.layout();
    let text = "莓".repeat(10) + "ab";
    let (mut req, ctx, frame) = fixture(
        &ui,
        editor,
        Action::Input {
            text: text.clone() + "x",
        },
    );
    assert!(req
        .dispatch(&ctx, || panic!("oversize input sampled the tree"))
        .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");
    req.action = Action::Input { text: text.clone() };
    let Dispatch::Input(edit) = req.dispatch(&ctx, || Ok(frame)).unwrap() else {
        panic!()
    };
    assert_eq!(edit.node_id(), ctx.node_id.get());
    ui.set_input_text(editor, edit.text().as_bytes()).unwrap();
    let state = ui.text_input_state(editor).unwrap();
    assert_eq!(
        (state.text, state.caret, state.focused),
        (text.as_bytes(), 32, true)
    );
}

#[test]
fn swipe_advances_the_bound_pager_without_a_pointer() {
    let mut ui = Ui::<16>::new(320, 140);
    let mut pager = SwipePager::new(2);
    let root = ui.root();
    pager.attach(&mut ui, root).unwrap();
    let page = pager.page_node(0).unwrap();
    ui.set_a11y(page, A11Y_ROLE_DOCUMENT, b"page").unwrap();
    ui.layout();
    let (req, mut ctx, frame) = fixture(
        &ui,
        page,
        Action::Swipe {
            direction: Direction::Left,
        },
    );
    ctx.form = "watch".into();
    assert!(req
        .dispatch(&ctx, || panic!("watch sampled the tree"))
        .is_err());
    assert_eq!(pager.page(), 0);
    ctx.form = "desktop".into();
    let Dispatch::Swipe { node_id, direction } = req.dispatch(&ctx, || Ok(frame)).unwrap() else {
        panic!()
    };
    assert_eq!(node_id, ctx.node_id.get());
    assert_eq!(pager.page_node(pager.page()), Some(page));
    let next = match direction {
        Direction::Left => pager.page().checked_add(1),
        Direction::Right => pager.page().checked_sub(1),
    }
    .unwrap();
    pager.snap_to(&mut ui, next);
    assert_eq!(pager.page(), 1);
}
