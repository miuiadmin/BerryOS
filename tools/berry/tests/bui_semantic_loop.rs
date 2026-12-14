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
    desc::{TextProps, TextStyle},
    sem::{A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_ROLE_TEXT},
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
fn text(blob: &[u8]) -> Option<&str> {
    let [1, 0, 0x04, lo, hi, bytes @ ..] = blob.get(6..)? else {
        return None;
    };
    if bytes.len() != usize::from(u16::from_le_bytes([*lo, *hi]))
        || !(1..=A11Y_LABEL_MAX).contains(&bytes.len())
    {
        return None;
    }
    TextBuf::new(bytes).ok()?;
    std::str::from_utf8(bytes).ok()
}

fn update(
    session: &mut BuiReloadSession<'_>,
    ui: &mut Ui<4>,
    node: NodeId,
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
    let receipt = session.apply(context, generation, candidate, |b| text(b).is_some())?;
    let label = text(session.snapshot().bytes).unwrap().as_bytes();
    ui.set_text(node, label).unwrap();
    ui.set_a11y(node, A11Y_ROLE_TEXT, label).unwrap();
    Ok(receipt)
}

fn capture(ui: &mut Ui<4>, node: NodeId, expected: &[u8]) -> (Vec<u8>, [u8; A11Y_REGION_LEN]) {
    ui.layout();
    ui.invalidate(node).unwrap();
    let mut glyphs = [GlyphPos { ch: 0, x: 0, y: 0 }; A11Y_LABEL_MAX];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut glyphs, &mut enc);
    let list = enc.finish();
    let mut painted = Vec::new();
    for cmd in list.iter() {
        if let Cmd::DrawGlyphRun { run } = cmd {
            painted.extend(run.glyphs.iter().map(|g| g.ch));
        }
    }
    assert_eq!(painted, expected);
    let target = TextureDesc::new(256, 16, 1024, TextureFormat::Rgbx).unwrap();
    let mut pixels = vec![0; 1024 * 16];
    Queue::new()
        .submit(&list, &mut pixels, &target, &PassDescriptor::clear(0, 0, 0))
        .unwrap();
    assert!(pixels.iter().any(|&b| b != 0));
    let _ = ui.drain_damage();

    let mut scratch = [A11yRegion {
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
    let mut wire = [0; A11Y_REGION_LEN];
    assert_eq!(
        ui.dump_a11y_snapshot(&mut scratch, &mut wire),
        Ok(wire.len())
    );
    (pixels, wire)
}

fn stable(dir: &Path, first: u64, gold: &str, code: i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(dir)
        .env("BERRY_HOME", dir.join("unused"))
        .args(["semantic-stable", "--json", "--expect", gold])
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

fn pair(
    dir: &Path,
    ui: &mut Ui<4>,
    node: NodeId,
    first: u64,
    expected: &[u8],
    gold: &str,
) -> (Vec<u8>, [u8; A11Y_REGION_LEN]) {
    let mut sample = |id: u64| {
        let frame = capture(ui, node, expected);
        let bytes = [&id.to_le_bytes()[..], &frame.1[..]].concat();
        fs::write(dir.join(format!("{id}.frame")), bytes).unwrap();
        frame
    };
    let a = sample(first);
    assert!(
        a == sample(first + 1),
        "unstable pixels or semantic snapshot"
    );
    stable(dir, first, gold, 0);
    a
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
    let node = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Text,
                key: 1,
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
        .unwrap();

    let off = pack(dir, "[[node]]\nkind='text'\nlabel='Off'\n");
    let one = update(&mut session, &mut ui, node, 0, &off, true).unwrap();
    assert!(one.changed && one.generation == 1);
    assert_eq!(session.snapshot().bytes, off);
    let old = pair(dir, &mut ui, node, 1, b"Off", "old.json");

    let on = pack(dir, "[[node]]\nkind='text'\nlabel='On'\n");
    let two = update(&mut session, &mut ui, node, 1, &on, true).unwrap();
    assert!(two.changed && two.generation == 2);
    assert_eq!(session.snapshot().bytes, on);
    let new = pair(dir, &mut ui, node, 3, b"On", "new.json");
    assert!(old.0 != new.0, "repaint did not change pixels");
    assert_ne!(old.1, new.1);
    stable(dir, 3, "old.json", 7);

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
            update(&mut session, &mut ui, node, 2, candidate, granted),
            Err(error)
        );
        assert_eq!(session.snapshot().generation, 2);
        assert_eq!(session.snapshot().bytes, on);
        assert!(pair(dir, &mut ui, node, first, b"On", "new.json") == new);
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
