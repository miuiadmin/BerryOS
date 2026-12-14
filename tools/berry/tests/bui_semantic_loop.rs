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
    desc::{ColProps, TextProps, TextStyle},
    layout::CrossAlign,
    sem::{A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_ROLE_DOCUMENT, A11Y_ROLE_TEXT},
    NodeId, Props, TextBuf, Ui, ViewKind, ViewSpec,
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

fn update<const N: usize>(
    session: &mut BuiReloadSession<'_>,
    ui: &mut Ui<4>,
    nodes: [NodeId; N],
    generation: u64,
    candidate: &[u8],
    permission_granted: bool,
) -> Result<BuiApplyReceipt, BuiReloadError> {
    // Local policy inputs, not a guest grant or data supplied by the BUI.
    let context = BuiReloadContext {
        build: BuildType::UserDebug,
        debuggable: true,
        trusted: true,
        permission_granted,
    };
    let receipt = session.apply(context, generation, candidate, |b| labels::<N>(b).is_some())?;
    for (node, label) in nodes
        .into_iter()
        .zip(labels::<N>(session.snapshot().bytes).unwrap())
    {
        ui.set_text(node, label.as_bytes()).unwrap();
        ui.set_a11y(node, A11Y_ROLE_TEXT, label.as_bytes()).unwrap();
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
    (pixels, wire)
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
    let mut ui = Ui::<4>::new(256, 16);
    let root = ui.root();
    let node = add_text(&mut ui, root, 1);

    let off = pack(dir, "[[node]]\nkind='text'\nlabel='Off'\n");
    let one = update(&mut session, &mut ui, [node], 0, &off, true).unwrap();
    assert!(one.changed && one.generation == 1);
    assert_eq!(session.snapshot().bytes, off);
    let old = pair(dir, &mut ui, &[(node, b"Off")], 1, "old.json");

    let on = pack(dir, "[[node]]\nkind='text'\nlabel='On'\n");
    let two = update(&mut session, &mut ui, [node], 1, &on, true).unwrap();
    assert!(two.changed && two.generation == 2);
    assert_eq!(session.snapshot().bytes, on);
    let new = pair(dir, &mut ui, &[(node, b"On")], 3, "new.json");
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
            update(&mut session, &mut ui, [node], 2, candidate, granted),
            Err(error)
        );
        assert_eq!(session.snapshot().generation, 2);
        assert_eq!(session.snapshot().bytes, on);
        assert!(pair(dir, &mut ui, &[(node, b"On")], first, "new.json") == new);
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

#[test]
fn two_retained_text_rows_commit_together_and_match_whole_tree() {
    let root = std::env::temp_dir().join(format!("berry-bui-tree-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let dir = &temp.0;
    // Literal expectations, not derived from the source, UI, P0 or CLI output.
    for (file, top, w1, bottom, w2) in [
        ("a.json", "Off", 24, "Low", 24),
        ("b.json", "On", 16, "Low", 24),
        ("c.json", "On", 16, "High", 32),
        ("d.json", "Idle", 32, "Mid", 24),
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
    let (mut active, mut staging) = ([0; 128], [0; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let mut ui = Ui::<4>::new(256, 32);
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
        let receipt = update(&mut session, &mut ui, nodes, generation, &blob, true).unwrap();
        assert!(receipt.changed && receipt.generation == generation + 1);
        assert_eq!(session.snapshot().bytes, blob);
        let first = generation * 2 + 1;
        let rows = [(nodes[0], top.as_bytes()), (nodes[1], bottom.as_bytes())];
        let current = pair(dir, &mut ui, &rows, first, gold);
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
            update(&mut session, &mut ui, nodes, 4, candidate, granted),
            Err(error)
        );
        assert_eq!(session.snapshot().generation, 4);
        assert_eq!(session.snapshot().bytes, committed);
        assert!(
            pair(
                dir,
                &mut ui,
                &[(nodes[0], b"Idle"), (nodes[1], b"Mid")],
                first,
                gold
            ) == last
        );
    }
    assert!(!dir.join("unused").exists());
}
