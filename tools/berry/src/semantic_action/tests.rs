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

fn docs(request: &Request, context: &Context) -> (Vec<u8>, Vec<u8>) {
    let action = match &request.action {
        Action::Input { text } => serde_json::json!({"kind": "input", "text": text}),
        Action::Swipe { direction } => serde_json::json!({
            "kind": "swipe",
            "direction": match direction {
                Direction::Left => "left",
                Direction::Right => "right",
            },
        }),
    };
    let request = serde_json::json!({
        "schema": request.schema,
        "seq": request.seq,
        "frame_id": request.frame_id,
        "node_id": request.node_id,
        "action": action,
    });
    let context = serde_json::json!({
        "schema": context.schema,
        "form": context.form,
        "screen_on": context.screen_on,
        "production": context.production,
        "gui8": context.gui8,
        "frame_sha256": context.frame_sha256,
        "node_id": context.node_id,
        "capability": context.capability,
    });
    (
        serde_json::to_vec(&request).unwrap(),
        serde_json::to_vec(&context).unwrap(),
    )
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

#[test]
fn consumer_commits_text_only_after_the_complete_frame_and_preserves_old_text_on_reject() {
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
    let (mut request, context, frame) = fixture(
        &ui,
        editor,
        Action::Input {
            text: text.clone(),
        },
    );
    let (request_bytes, context_bytes) = docs(&request, &context);
    let mut pager = SwipePager::new(1);
    let report = consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .unwrap();
    assert_eq!(report["status"], "consumed");
    assert_eq!(report["action"]["kind"], "input");
    assert_eq!(ui.input_text(editor).unwrap(), text.as_bytes());

    // An over-cap edit is rejected before the setter, so the committed value
    // above remains intact rather than being partially replaced.
    request.action = Action::Input {
        text: "x".repeat(33),
    };
    let (request_bytes, context_bytes) = docs(&request, &context);
    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), text.as_bytes());

    // A full-tree drift is rejected before the target is looked up or edited.
    ui.set_a11y(editor, A11Y_ROLE_TEXT, b"changed").unwrap();
    request.action = Action::Input { text: "new".into() };
    let (request_bytes, context_bytes) = docs(&request, &context);
    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), text.as_bytes());
}

#[test]
fn consumer_rejects_text_that_has_no_post_state_change() {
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

    let (request, context, frame) = fixture(
        &ui,
        editor,
        Action::Input {
            text: "old".into(),
        },
    );
    let (request_bytes, context_bytes) = docs(&request, &context);
    let mut pager = SwipePager::new(1);
    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");
}

#[test]
fn consumer_rejects_malformed_oversize_stale_capability_and_watch_without_mutation() {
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
    let (request, context, frame) = fixture(
        &ui,
        editor,
        Action::Input {
            text: "new".into(),
        },
    );
    let (request_bytes, context_bytes) = docs(&request, &context);
    let mut pager = SwipePager::new(1);

    let mut malformed = request_bytes.clone();
    malformed[0] = b'[';
    assert!(consume_fixture(&mut ui, &mut pager, &malformed, &context_bytes, &frame).is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");

    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &vec![b' '; MAX_JSON + 1],
        &context_bytes,
        &frame,
    )
    .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");

    let mut stale_context = context_bytes.clone();
    let mut context_value: serde_json::Value = serde_json::from_slice(&stale_context).unwrap();
    context_value["frame_sha256"] = serde_json::Value::String("0".repeat(64));
    stale_context = serde_json::to_vec(&context_value).unwrap();
    assert!(consume_fixture(&mut ui, &mut pager, &request_bytes, &stale_context, &frame).is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");

    let mut wrong_cap = context_value;
    wrong_cap["frame_sha256"] = serde_json::Value::String(sha256_hex(&frame));
    wrong_cap["capability"] = serde_json::Value::String("swipe".into());
    let wrong_cap = serde_json::to_vec(&wrong_cap).unwrap();
    assert!(consume_fixture(&mut ui, &mut pager, &request_bytes, &wrong_cap, &frame).is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");

    for form in ["watch", "server-headless"] {
        let mut denied: serde_json::Value = serde_json::from_slice(&context_bytes).unwrap();
        denied["form"] = serde_json::Value::String(form.into());
        let denied = serde_json::to_vec(&denied).unwrap();
        assert!(consume_fixture(&mut ui, &mut pager, &request_bytes, &denied, &frame).is_err());
        assert_eq!(ui.input_text(editor).unwrap(), b"old");
    }
    let mut screen_off: serde_json::Value = serde_json::from_slice(&context_bytes).unwrap();
    screen_off["screen_on"] = serde_json::Value::Bool(false);
    let screen_off = serde_json::to_vec(&screen_off).unwrap();
    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &screen_off,
        &frame,
    )
    .is_err());
    assert_eq!(ui.input_text(editor).unwrap(), b"old");
}

#[test]
fn consumer_swipe_is_node_bound_and_page_transition_is_atomic() {
    let mut ui = Ui::<16>::new(320, 140);
    let mut pager = SwipePager::new(2);
    let root = ui.root();
    pager.attach(&mut ui, root).unwrap();
    let page = pager.page_node(0).unwrap();
    ui.set_a11y(page, A11Y_ROLE_DOCUMENT, b"page").unwrap();
    ui.layout();
    let (request, context, frame) = fixture(
        &ui,
        page,
        Action::Swipe {
            direction: Direction::Left,
        },
    );
    let (request_bytes, context_bytes) = docs(&request, &context);
    let report = consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .unwrap();
    assert_eq!(report["page_from"], 0);
    assert_eq!(report["page_to"], 1);
    assert_eq!(pager.page(), 1);

    // The same frame is stale for the new current page and must leave page 1
    // selected; no pointer coordinates or partial pager update are involved.
    assert!(consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame,
    )
    .is_err());
    assert_eq!(pager.page(), 1);
}
