//! Host-only: real BUI compiler, retained UI, software pixels and offline CLI.
use berry_gfx::{
    cmd::{Cmd, Color, CommandEncoder, GlyphPos},
    color::{TextureDesc, TextureFormat},
    font::FontSize,
    pass::PassDescriptor,
    queue::Queue,
};
use berry_svcctl::{
    BuiApplyReceipt, BuiReloadContext, BuiReloadError, BuiReloadSession, BuildType,
    ReloadDenyReason,
};
use berry_ui::{
    damage::{DamageSet, RectI},
    desc::{ColProps, RectProps, TextProps, TextStyle},
    diagnostic::LayoutDumpEntry,
    layout::CrossAlign,
    sem::{
        A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_ROLE_DOCUMENT, A11Y_ROLE_IMAGE,
        A11Y_ROLE_TEXT,
    },
    NodeId, Props, TextBuf, Ui, UiError, ViewKind, ViewSpec,
};
use serde_json::{json, Value};
use std::{fs, path::Path, path::PathBuf, process::Command};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pack(dir: &Path, source: &str) -> Vec<u8> {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mkbui.py");
    fs::write(dir.join("title.bui.toml"), source).unwrap();
    let out = Command::new("python3")
        .current_dir(dir)
        .arg("-B")
        .arg(tool)
        .args(["pack", "title.bui.toml", "-o", "title.bui"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    fs::read(dir.join("title.bui")).unwrap()
}

// The session already checks BUI1 framing. Narrow that grammar before commit.
fn labels<const N: usize>(blob: &[u8]) -> Option<[&str; N]> {
    let [lo, hi, payload @ ..] = blob.get(6..)? else {
        return None;
    };
    if usize::from(u16::from_le_bytes([*lo, *hi])) != N {
        return None;
    }
    let mut rest = payload;
    let mut result = [""; N];
    for label in &mut result {
        let [0x04, lo, hi, bytes @ ..] = rest else {
            return None;
        };
        let len = usize::from(u16::from_le_bytes([*lo, *hi]));
        if !(1..=A11Y_LABEL_MAX).contains(&len) {
            return None;
        }
        let (value, tail) = bytes.split_at_checked(len)?;
        TextBuf::new(value).ok()?;
        *label = std::str::from_utf8(value).ok()?;
        rest = tail;
    }
    rest.is_empty().then_some(result)
}

fn text(blob: &[u8]) -> Option<&str> {
    Some(labels::<1>(blob)?[0])
}

trait UpdateOwner<const N: usize>: Sized {
    fn ui(&self) -> &Ui<4>;
    fn ui_mut(&mut self) -> &mut Ui<4>;
    fn nodes(&self) -> [NodeId; N];
}

struct TextTarget {
    ui: Box<Ui<4>>,
    nodes: [NodeId; 1],
}

impl UpdateOwner<1> for TextTarget {
    fn ui(&self) -> &Ui<4> {
        &self.ui
    }
    fn ui_mut(&mut self) -> &mut Ui<4> {
        &mut self.ui
    }
    fn nodes(&self) -> [NodeId; 1] {
        self.nodes
    }
}

fn text_target() -> TextTarget {
    let mut ui = Box::new(Ui::<4>::new(256, 16));
    let root = ui.root();
    let node = add_text(&mut ui, root, 1);
    TextTarget { ui, nodes: [node] }
}

fn update<const N: usize, O: UpdateOwner<N>>(
    session: &mut BuiReloadSession<'_>,
    live: &mut O,
    generation: u64,
    candidate: &[u8],
    permission_granted: bool,
    build: impl FnOnce() -> Result<O, UiError>,
) -> Result<BuiApplyReceipt, BuiReloadError> {
    // Local policy inputs, not a guest grant or data supplied by the BUI.
    let context = BuiReloadContext {
        build: BuildType::UserDebug,
        debuggable: true,
        trusted: true,
        permission_granted,
    };
    let identical = session.snapshot().bytes == candidate;
    let mut staged: Option<O> = None;
    let receipt = session.apply(context, generation, candidate, |blob| {
        let Some(values) = labels::<N>(blob) else {
            return false;
        };
        // Validate every live target before constructing or publishing a candidate.
        if live
            .nodes()
            .into_iter()
            .any(|node| live.ui().kind_of(node) != Ok(ViewKind::Text))
        {
            return false;
        }
        if identical {
            return true;
        }
        let mut next = match build() {
            Ok(next) => next,
            Err(_) => return false,
        };
        for (node, label) in next.nodes().into_iter().zip(values) {
            let result = next
                .ui_mut()
                .set_text(node, label.as_bytes())
                .and_then(|()| next.ui_mut().set_a11y(node, A11Y_ROLE_TEXT, label.as_bytes()));
            if result.is_err() || next.ui().text_content(node) != Some(label.as_bytes()) {
                return false;
            }
        }
        staged = Some(next);
        true
    })?;
    if receipt.changed {
        if let Some(next) = staged.take() {
            *live = next;
        } else {
            // This is unreachable for a changed receipt: the callback only returns
            // true with a staged owner for non-identical bytes. Keep it a normal
            // error rather than panic if that invariant ever changes.
            return Err(BuiReloadError::AppRejected);
        }
    }
    Ok(receipt)
}

const ROW_BYTES: usize = 1024 * 16;
type Sample = (Vec<u8>, Vec<u8>);

fn capture(ui: &mut Ui<4>, rows: &[(NodeId, &[u8])], records: usize) -> Sample {
    ui.layout();
    for &(node, _) in rows {
        ui.invalidate(node).unwrap();
    }
    let mut glyphs = vec![GlyphPos { ch: 0, x: 0, y: 0 }; A11Y_LABEL_MAX * rows.len()];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut glyphs, &mut enc);
    let list = enc.finish();
    let mut painted = vec![Vec::new(); rows.len()];
    for cmd in list.iter() {
        if let Cmd::DrawGlyphRun { run } = cmd {
            for g in run.glyphs {
                let row = g.y as usize / 16;
                assert_eq!(
                    (g.x as usize, g.y as usize),
                    (painted[row].len() * 8, row * 16)
                );
                painted[row].push(g.ch);
            }
        }
    }
    for (actual, &(_, expected)) in painted.iter().zip(rows) {
        assert_eq!(actual, expected);
    }
    let target = TextureDesc::new(256, 16 * rows.len(), 1024, TextureFormat::Rgbx).unwrap();
    let mut pixels = vec![0; ROW_BYTES * rows.len()];
    Queue::new()
        .submit(&list, &mut pixels, &target, &PassDescriptor::clear(0, 0, 0))
        .unwrap();
    for row in pixels.chunks_exact(ROW_BYTES) {
        assert!(row.chunks_exact(4).any(|p| p[..3] != [0; 3]));
    }
    let _ = ui.drain_damage();
    (pixels, semantic_bytes(ui, records))
}

fn semantic_bytes(ui: &Ui<4>, records: usize) -> Vec<u8> {
    let mut scratch = vec![
        A11yRegion {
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
        };
        records
    ];
    let mut wire = vec![0; A11Y_REGION_LEN * records];
    assert_eq!(
        ui.dump_a11y_snapshot(&mut scratch, &mut wire),
        Ok(wire.len())
    );
    wire
}

fn stable(dir: &Path, first: u64, gold: &str, code: i32, flags: &[&str]) {
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(dir)
        .env("BERRY_HOME", dir.join("unused"))
        .args(["semantic-stable", "--json", "--expect", gold])
        .args(flags)
        .arg("--frame")
        .arg(format!("{first}.frame"))
        .arg("--frame")
        .arg(format!("{}.frame", first + 1))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let event: Value = serde_json::from_slice(&out.stdout).unwrap();
    if code == 0 {
        assert_eq!(
            event,
            json!({"v":1,"t":"semantic_stable","schema":"berry.semantic-stable.v1",
                   "status":"stable","frames":2,"frame_ids":[first,first+1],
                   "source":"offline-file","guest_confirmed":false})
        );
    } else {
        assert_eq!(event["t"], "error");
        assert_eq!(event["code"], 7);
        assert!(event["message"]
            .as_str()
            .unwrap()
            .contains("differs from expectation"));
    }
}

const WHOLE: &[&str] = &["--tree", "--whole-tree"];

fn pair(dir: &Path, ui: &mut Ui<4>, rows: &[(NodeId, &[u8])], first: u64, gold: &str) -> Sample {
    let (records, flags) = match rows.len() {
        1 => (1, &[][..]),
        2 => (3, WHOLE),
        _ => unreachable!(),
    };
    let mut sample = |id: u64| {
        let frame = capture(ui, rows, records);
        let bytes = [&id.to_le_bytes()[..], &frame.1[..]].concat();
        fs::write(dir.join(format!("{id}.frame")), bytes).unwrap();
        frame
    };
    let a = sample(first);
    assert!(
        a == sample(first + 1),
        "unstable pixels or semantic snapshot"
    );
    stable(dir, first, gold, 0, flags);
    a
}

fn add_text(ui: &mut Ui<4>, root: NodeId, key: u64) -> NodeId {
    ui.add(
        root,
        ViewSpec {
            kind: ViewKind::Text,
            key,
            props: Props::Text(TextProps {
                style: TextStyle::new(
                    Color {
                        r: 255,
                        g: 255,
                        b: 255,
                    },
                    FontSize::S8x16,
                ),
                text: TextBuf::new(b"").unwrap(),
            }),
        },
    )
    .unwrap()
}

#[test]
fn edits_repaint_one_retained_text_node_and_rejections_preserve_it() {
    let root = std::env::temp_dir().join(format!("berry-bui-loop-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let dir = &temp.0;
    // Independent of the compiler, decoded candidate, layout and captured records.
    for (file, label, width) in [("old.json", "Off", 24), ("new.json", "On", 16)] {
        let gold = json!({"v":1,"t":"semantic_snapshot","schema":"berry.semantic-snapshot.v1",
            "source":"offline-file","regions":[{"node_id":1,"parent_id":0,"x":0,"y":0,
            "w":width,"h":16,"role":2,"actions":2,"state":1,"label":label}]});
        fs::write(dir.join(file), serde_json::to_vec(&gold).unwrap()).unwrap();
    }
    let (mut active, mut staging) = ([0; 128], [0; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let mut live = text_target();
    let node = live.nodes[0];

    let off = pack(dir, "[[node]]\nkind='text'\nlabel='Off'\n");
    let one = update(&mut session, &mut live, 0, &off, true, || Ok(text_target())).unwrap();
    assert!(one.changed && one.generation == 1);
    assert_eq!(session.snapshot().bytes, off);
    let old = pair(dir, &mut live.ui, &[(node, b"Off")], 1, "old.json");

    let on = pack(dir, "[[node]]\nkind='text'\nlabel='On'\n");
    let two = update(&mut session, &mut live, 1, &on, true, || Ok(text_target())).unwrap();
    assert!(two.changed && two.generation == 2);
    assert_eq!(session.snapshot().bytes, on);
    let new = pair(dir, &mut live.ui, &[(live.nodes[0], b"On")], 3, "new.json");
    assert!(old.0 != new.0, "repaint did not change pixels");
    assert_ne!(old.1, new.1);
    stable(dir, 3, "old.json", 7, &[]);

    for (first, candidate, granted, error) in [
        (
            5,
            &off[..off.len() - 1],
            true,
            BuiReloadError::RouteDenied(ReloadDenyReason::InvalidBuiTlv),
        ),
        (7, off.as_slice(), false, BuiReloadError::PermissionDenied),
    ] {
        assert_eq!(
            update(&mut session, &mut live, 2, candidate, granted, || Ok(text_target())),
            Err(error)
        );
        assert_eq!(session.snapshot().generation, 2);
        assert_eq!(session.snapshot().bytes, on);
        assert!(pair(dir, &mut live.ui, &[(live.nodes[0], b"On")], first, "new.json") == new);
    }
    assert!(!dir.join("unused").exists());
}

#[test]
fn narrow_application_contract_is_checked_before_commit() {
    let (mut a, mut b) = ([0; 128], [0; 128]);
    let mut session = BuiReloadSession::new_empty(&mut a, &mut b);
    let context = BuiReloadContext {
        build: BuildType::UserDebug,
        debuggable: true,
        trusted: true,
        permission_granted: true,
    };
    for bad in [
        &b"BUI1\x01\0\x01\0\x04\0\0"[..],
        b"BUI1\x01\0\x01\0\x04\x01\0\xff",
        b"BUI1\x01\0\x01\0\x03\x01\0x",
        b"BUI1\x01\0\x02\0\x04\x01\0x\x04\x01\0y",
        b"BUI1\x01\0\x01\0\x04\x21\0abcdefghijklmnopqrstuvwxyz1234567",
    ] {
        assert_eq!(
            session.apply(context, 0, bad, |b| text(b).is_some()),
            Err(BuiReloadError::AppRejected)
        );
        assert_eq!(session.snapshot().generation, 0);
        assert!(session.snapshot().bytes.is_empty());
    }
    let exact = "BUI1\x01\0\x01\0\x04\x20\0abcdefghijklmnopqrstuvwxyz中文";
    session
        .apply(context, 0, exact.as_bytes(), |b| text(b).is_some())
        .unwrap();
    assert_eq!(
        text(session.snapshot().bytes),
        Some("abcdefghijklmnopqrstuvwxyz中文")
    );
}

fn write_tree_golds(dir: &Path) {
    // Literal expectations, not derived from the source, UI, P0 or CLI output.
    for (file, top, w1, bottom, w2) in [
        ("a.json", "Off", 24, "Low", 24),
        ("b.json", "On", 16, "Low", 24),
        ("c.json", "On", 16, "High", 32),
        ("d.json", "Idle", 32, "Mid", 24),
        ("e.json", "Busy", 32, "Max", 24),
    ] {
        let gold = json!({"v":1,"t":"semantic_tree","schema":"berry.semantic-tree.v1",
        "source":"offline-file","mode":"whole-tree","roots":[1],"missing_parents":[],
        "nodes":[
            {"node_id":1,"parent_id":0,"children":[2,3],"x":0,"y":0,"w":256,"h":32,
             "role":6,"actions":2,"state":1,"label":"Panel"},
            {"node_id":2,"parent_id":1,"children":[],"x":0,"y":0,"w":w1,"h":16,
             "role":2,"actions":2,"state":1,"label":top},
            {"node_id":3,"parent_id":1,"children":[],"x":0,"y":16,"w":w2,"h":16,
             "role":2,"actions":2,"state":1,"label":bottom}
        ]});
        fs::write(dir.join(file), serde_json::to_vec(&gold).unwrap()).unwrap();
    }
}

struct Panel {
    ui: Box<Ui<4>>,
    panel: NodeId,
    nodes: [NodeId; 2],
}

impl UpdateOwner<2> for Panel {
    fn ui(&self) -> &Ui<4> {
        &self.ui
    }
    fn ui_mut(&mut self) -> &mut Ui<4> {
        &mut self.ui
    }
    fn nodes(&self) -> [NodeId; 2] {
        self.nodes
    }
}

fn text_panel() -> Panel {
    let mut ui = Box::new(Ui::<4>::new(256, 32));
    let root = ui.root();
    let panel = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 1,
                props: Props::Col(ColProps {
                    gap: 0,
                    w: Some(256),
                    h: Some(32),
                    cross: CrossAlign::Start,
                }),
            },
        )
        .unwrap();
    ui.set_a11y(panel, A11Y_ROLE_DOCUMENT, b"Panel").unwrap();
    let nodes = [add_text(&mut ui, panel, 2), add_text(&mut ui, panel, 3)];
    Panel { ui, panel, nodes }
}

#[test]
fn two_retained_text_rows_commit_together_and_match_whole_tree() {
    let root = std::env::temp_dir().join(format!("berry-bui-tree-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let dir = &temp.0;
    write_tree_golds(dir);
    let (mut active, mut staging) = ([0; 128], [0; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let mut live = text_panel();
    let nodes = live.nodes;
    let compile = |top: &str, bottom: &str| {
        pack(
            dir,
            &format!(
                "[[node]]\nkind='text'\nlabel='{top}'\n[[node]]\nkind='text'\nlabel='{bottom}'\n"
            ),
        )
    };
    let mut previous: Option<(Sample, &str)> = None;
    for (generation, top, bottom, gold, changed) in [
        (0, "Off", "Low", "a.json", [true, true]),
        (1, "On", "Low", "b.json", [true, false]),
        (2, "On", "High", "c.json", [false, true]),
        (3, "Idle", "Mid", "d.json", [true, true]),
    ] {
        let blob = compile(top, bottom);
        let receipt = update(
            &mut session,
            &mut live,
            generation,
            &blob,
            true,
            || Ok(text_panel()),
        )
        .unwrap();
        assert!(receipt.changed && receipt.generation == generation + 1);
        assert_eq!(session.snapshot().bytes, blob);
        let first = generation * 2 + 1;
        let rows = [(nodes[0], top.as_bytes()), (nodes[1], bottom.as_bytes())];
        let current = pair(dir, &mut live.ui, &rows, first, gold);
        if let Some((old, stale)) = previous {
            for (i, dirty) in changed.into_iter().enumerate() {
                let range = i * ROW_BYTES..(i + 1) * ROW_BYTES;
                assert_eq!(old.0[range.clone()] != current.0[range], dirty, "row {i}");
            }
            assert_ne!(old.1, current.1);
            stable(dir, first, stale, 7, WHOLE);
        }
        previous = Some((current, gold));
    }
    let (last, gold) = previous.unwrap();
    let committed = session.snapshot().bytes.to_vec();
    let next = compile("Busy", "Max");
    let mut invalid = next.clone();
    *invalid.last_mut().unwrap() = 0xff; // intact TLV, invalid second label
    for (first, candidate, granted, error) in [
        (
            9,
            &next[..next.len() - 1],
            true,
            BuiReloadError::RouteDenied(ReloadDenyReason::InvalidBuiTlv),
        ),
        (11, invalid.as_slice(), true, BuiReloadError::AppRejected),
        (13, next.as_slice(), false, BuiReloadError::PermissionDenied),
    ] {
        assert_eq!(
            update(
                &mut session,
                &mut live,
                4,
                candidate,
                granted,
                || Ok(text_panel()),
            ),
            Err(error)
        );
        assert_eq!(session.snapshot().generation, 4);
        assert_eq!(session.snapshot().bytes, committed);
        assert!(
            pair(
                dir,
                &mut live.ui,
                &[(nodes[0], b"Idle"), (nodes[1], b"Mid")],
                first,
                gold
            ) == last
        );
    }
    assert!(!dir.join("unused").exists());
}

// 只测同步宿主调用方；BuiReloadSession 只管字节与代数，不替应用回滚 UI。
mod transaction {
    use super::*;

    const OLD: &[u8] = b"BUI1\x01\0\x02\0\x04\x04\0Idle\x04\x03\0Mid";
    const NEXT: &[u8] = b"BUI1\x01\0\x02\0\x04\x04\0Busy\x04\x03\0Max";

    fn initial(session: &mut BuiReloadSession<'_>) -> Panel {
        let mut live = text_panel();
        update(session, &mut live, 0, OLD, true, || Ok(text_panel())).unwrap();
        live
    }

    // 真实错型：替换槽时同时更换句柄，避免把“错型”误测成“过期句柄”。
    fn replace_bottom(panel: &mut Panel) {
        panel.ui.remove(panel.nodes[1]).unwrap();
        let rect = panel
            .ui
            .add(
                panel.panel,
                ViewSpec {
                    kind: ViewKind::Rect,
                    key: 3,
                    props: Props::Rect(RectProps {
                        bg: Color {
                            r: 40,
                            g: 80,
                            b: 160,
                        },
                        w: Some(24),
                        h: Some(16),
                        radius: 0,
                    }),
                },
            )
            .unwrap();
        panel.ui.set_a11y(rect, A11Y_ROLE_IMAGE, b"Box").unwrap();
        panel.nodes[1] = rect;
    }

    #[derive(Default)]
    struct Trace {
        checked: Vec<NodeId>,
        writes: Vec<Result<(), UiError>>,
        swaps: usize,
    }

    fn submit(
        session: &mut BuiReloadSession<'_>,
        live: &mut Panel,
        expected: u64,
        bytes: &[u8],
        build: impl FnOnce() -> Panel,
        trace: &mut Trace,
    ) -> Result<BuiApplyReceipt, BuiReloadError> {
        let context = BuiReloadContext {
            build: BuildType::UserDebug,
            debuggable: true,
            trusted: true,
            permission_granted: true,
        };
        let identical = session.snapshot().bytes == bytes;
        let mut staged = None;
        let receipt = session.apply(context, expected, bytes, |blob| {
            let Some(values) = labels::<2>(blob) else {
                return false;
            };
            // 校验全部活目标后才允许首笔写；重复帧仍须经过会话授权、代数及应用预检。
            for id in live.nodes {
                trace.checked.push(id);
                if live.ui.kind_of(id) != Ok(ViewKind::Text) {
                    return false;
                }
            }
            if identical {
                return true;
            }
            // 错误只丢弃候选，绝不在原树上重放描述（重建会改变原句柄代数）。
            let mut next = build();
            for (id, label) in next.nodes.into_iter().zip(values) {
                let result = next
                    .ui
                    .set_text(id, label.as_bytes())
                    .and_then(|()| next.ui.set_a11y(id, A11Y_ROLE_TEXT, label.as_bytes()));
                trace.writes.push(result);
                if result.is_err() || next.ui.text_content(id) != Some(label.as_bytes()) {
                    return false;
                }
            }
            staged = Some(next);
            true
        })?;
        // apply 在回调后仍可能失败；只有成功换代才一次交换树和句柄，无二次写入。
        if let (true, Some(mut next)) = (receipt.changed, staged) {
            std::mem::swap(live, &mut next);
            trace.swaps += 1;
        }
        Ok(receipt)
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Snapshot {
        generation: u64,
        bytes: Vec<u8>,
        nodes: [NodeId; 2],
        kinds: [ViewKind; 2],
        text: [Option<Vec<u8>>; 2],
        layout: [LayoutDumpEntry; 4],
        damage: DamageSet,
        desc: Vec<u8>,
        tree: Vec<u8>,
    }

    // 必须在下一次布局、标脏或 drain 前调用。读的是整个 DamageSet，含 adds 与 full。
    fn snapshot(session: &BuiReloadSession<'_>, live: &Panel) -> Snapshot {
        let ui = &live.ui;
        let mut layout = [LayoutDumpEntry {
            id: live.panel,
            parent: None,
            first_child: None,
            next_sibling: None,
            kind: ViewKind::Root,
            key: 0,
            depth: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            bounds: RectI::new(0, 0, 0, 0),
            measured_w: 0,
            measured_h: 0,
            layout_dirty: false,
            paint_dirty: false,
        }; 4];
        assert_eq!(ui.dump_layout(&mut layout), Ok(4));
        let mut desc = vec![0; 1024];
        let used = ui.encode_desc(&mut desc).unwrap();
        desc.truncate(used);
        let current = session.snapshot();
        Snapshot {
            generation: current.generation,
            bytes: current.bytes.to_vec(),
            nodes: live.nodes,
            kinds: live.nodes.map(|id| ui.kind_of(id).unwrap()),
            text: live.nodes.map(|id| ui.text_content(id).map(<[u8]>::to_vec)),
            layout,
            damage: *ui.damage(),
            desc,
            tree: semantic_bytes(ui, 3),
        }
    }

    #[test]
    fn reject_mid_transaction() {
        let (mut a, mut b) = ([0; 128], [0; 128]);
        let mut session = BuiReloadSession::new_empty(&mut a, &mut b);
        let mut live = initial(&mut session);
        replace_bottom(&mut live);
        let rows: [(NodeId, &[u8]); 2] = [(live.nodes[0], b"Idle"), (live.nodes[1], b"")];
        let old_frame = capture(&mut live.ui, &rows, 3);
        assert!(live.ui.damage().is_empty());
        // 留一块待提交的小脏区，既能抓额外标脏，也能抓偷偷清空脏区。
        live.ui.invalidate_rect(RectI::new(9, 2, 3, 4));
        let before = snapshot(&session, &live);
        assert_eq!(before.generation, 1);
        assert_eq!(before.bytes, OLD);
        assert_eq!(before.kinds, [ViewKind::Text, ViewKind::Rect]);
        assert_eq!(before.text, [Some(b"Idle".to_vec()), None]);
        assert_eq!(before.damage.count, 1);
        let mut trace = Trace::default();
        assert_eq!(
            submit(&mut session, &mut live, 1, NEXT, text_panel, &mut trace),
            Err(BuiReloadError::AppRejected)
        );
        assert_eq!(trace.checked, before.nodes);
        assert!(trace.writes.is_empty());
        assert_eq!(trace.swaps, 0);
        assert_eq!(snapshot(&session, &live), before);
        assert!(capture(&mut live.ui, &rows, 3) == old_frame);
        assert!(live.ui.damage().is_empty());
    }

    #[test]
    fn update_rejects_second_shadow_write_atomically() {
        let (mut a, mut b) = ([0; 128], [0; 128]);
        let mut session = BuiReloadSession::new_empty(&mut a, &mut b);
        let mut live = initial(&mut session);
        live.ui.invalidate_rect(RectI::new(9, 2, 3, 4));
        let before = snapshot(&session, &live);
        assert_eq!(before.generation, 1);
        assert_eq!(before.bytes, OLD);
        assert_eq!(before.text, [Some(b"Idle".to_vec()), Some(b"Mid".to_vec())]);
        assert_eq!(before.kinds, [ViewKind::Text, ViewKind::Text]);
        assert_eq!(before.damage.count, 1);

        let faulty = || {
            let mut next = text_panel();
            replace_bottom(&mut next);
            Ok(next)
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            update(&mut session, &mut live, 1, NEXT, true, faulty)
        }));
        assert!(matches!(result, Ok(Err(BuiReloadError::AppRejected))));
        assert_eq!(snapshot(&session, &live), before);

        let stale = update(
            &mut session,
            &mut live,
            0,
            NEXT,
            true,
            || Err(UiError::NodeBad),
        );
        assert_eq!(stale, Err(BuiReloadError::StaleGeneration { expected: 0, current: 1 }));
        assert_eq!(snapshot(&session, &live), before);

        let repeat = update(
            &mut session,
            &mut live,
            1,
            OLD,
            true,
            || Err(UiError::NodeBad),
        );
        assert_eq!(repeat.as_ref().map(|r| r.changed), Ok(false));
        let repeat = repeat.unwrap();
        assert_eq!(repeat.generation, 1);
        assert_eq!(snapshot(&session, &live), before);

        let committed = update(
            &mut session,
            &mut live,
            1,
            NEXT,
            true,
            || Ok(text_panel()),
        );
        assert_eq!(committed.as_ref().map(|r| r.changed), Ok(true));
        let committed = committed.unwrap();
        assert!(committed.changed && committed.generation == 2);
        let after = snapshot(&session, &live);
        assert_eq!(after.bytes, NEXT);
        assert_eq!(after.text, [Some(b"Busy".to_vec()), Some(b"Max".to_vec())]);
        let repeat_next = update(
            &mut session,
            &mut live,
            2,
            NEXT,
            true,
            || Err(UiError::NodeBad),
        )
        .unwrap();
        assert!(!repeat_next.changed && repeat_next.generation == 2);
        assert_eq!(snapshot(&session, &live), after);
    }

    #[test]
    fn commit_and_idempotent() {
        let root = std::env::temp_dir().join(format!("berry-bui-txn-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let temp = Temp(root);
        let dir = &temp.0;
        write_tree_golds(dir);
        let (mut a, mut b) = ([0; 128], [0; 128]);
        let mut session = BuiReloadSession::new_empty(&mut a, &mut b);
        let mut live = initial(&mut session);
        let old_rows: [(NodeId, &[u8]); 2] = [(live.nodes[0], b"Idle"), (live.nodes[1], b"Mid")];
        let old = pair(dir, &mut live.ui, &old_rows, 1, "d.json");
        let before = snapshot(&session, &live);
        let mut trace = Trace::default();

        // 活树两行预检通过，但新模板第二槽错型。首笔已写入候选，第二笔真报 NodeBad。
        let faulty = || {
            let mut next = text_panel();
            replace_bottom(&mut next);
            next
        };
        assert_eq!(
            submit(&mut session, &mut live, 1, NEXT, faulty, &mut trace),
            Err(BuiReloadError::AppRejected)
        );
        assert_eq!(trace.writes, [Ok(()), Err(UiError::NodeBad)]);
        assert_eq!(trace.swaps, 0);
        assert_eq!(snapshot(&session, &live), before);
        assert!(pair(dir, &mut live.ui, &old_rows, 3, "d.json") == old);
        stable(dir, 3, "e.json", 7, WHOLE);

        // 同一代同一字节重试，两个像素行和整树金样必须一起切换。
        let mut trace = Trace::default();
        let committed = submit(&mut session, &mut live, 1, NEXT, text_panel, &mut trace).unwrap();
        assert!(committed.changed);
        assert_eq!(committed.generation, before.generation + 1);
        assert_eq!(trace.writes, [Ok(()), Ok(())]);
        assert_eq!(trace.swaps, 1);
        let rows: [(NodeId, &[u8]); 2] = [(live.nodes[0], b"Busy"), (live.nodes[1], b"Max")];
        let new = pair(dir, &mut live.ui, &rows, 5, "e.json");
        for (a, b) in old
            .0
            .chunks_exact(ROW_BYTES)
            .zip(new.0.chunks_exact(ROW_BYTES))
        {
            assert!(a != b, "本次两行都应重绘");
        }
        stable(dir, 5, "d.json", 7, WHOLE);
        let after = snapshot(&session, &live);
        assert_eq!(after.generation, 2);
        assert_eq!(after.bytes, NEXT);
        assert_eq!(after.text, [Some(b"Busy".to_vec()), Some(b"Max".to_vec())]);
        assert!(after.damage.is_empty());
        // “重复”指当前期望代，旧期望代即使字节相同也应被拒，不能跳过会话门。
        assert_eq!(
            submit(&mut session, &mut live, 1, NEXT, text_panel, &mut trace),
            Err(BuiReloadError::StaleGeneration {
                expected: 1,
                current: 2
            })
        );
        assert_eq!(trace.checked, before.nodes);
        let repeat = submit(&mut session, &mut live, 2, NEXT, text_panel, &mut trace).unwrap();
        assert!(!repeat.changed);
        assert_eq!(repeat.generation, committed.generation);
        assert_eq!(trace.checked[2..], after.nodes);
        assert_eq!(trace.writes.len(), 2);
        assert_eq!(trace.swaps, 1);
        assert_eq!(snapshot(&session, &live), after);
        assert!(pair(dir, &mut live.ui, &rows, 7, "e.json") == new);
    }
}
