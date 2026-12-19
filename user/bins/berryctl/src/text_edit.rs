//! 宿主和客机共用的无副作用预检。输入、标签和签名都不进入日志。
use berry_guiproto::tree_query::{self as tq, ActionStatus, TextEdit};

/// auto 只选唯一被投影 TE 动作位的时钟。模式 1 拒绝探针只读无此动作位的
/// 唯一文本记录；只接受 SignatureRequired，绝不把拒绝探针当作写授权。
pub fn clock_record(records: &[u8], probe: bool) -> Option<(u32, &[u8])> {
    if records.len() % tq::RECORD_LEN != 0 { return None; }
    let mut found = None;
    for r in records.chunks_exact(tq::RECORD_LEN) {
        if !tq::valid_record(r) { return None; }
        if r[16] != 2 || r[18] & 5 != 1 { continue; }
        let editable = r[17] & 8 != 0;
        // ROLE_TEXT 的 Focus+TextEdit（actions=9）专属 --text-input，
        // 旧 --text-edit / probe 绝不消费该节点。
        if r[17] == 9 { continue; }
        if probe && editable { return None; }
        if !probe && !editable { continue; }
        if found.is_some() { return None; }
        let id = u32::from_le_bytes(r[..4].try_into().ok()?);
        let value = &r[20..20 + usize::from(r[19])];
        if value.is_empty() { return None; }
        found = Some((id, value));
    }
    found
}

/// --text-input 只选择唯一 ROLE_TEXT、Focus+TextEdit（actions=9）、
/// visible+focused（state=3）且未禁用的节点；空初值是合法的。
pub fn input_record(records: &[u8]) -> Option<(u32, &[u8])> {
    if records.len() % tq::RECORD_LEN != 0 { return None; }
    let mut found = None;
    for r in records.chunks_exact(tq::RECORD_LEN) {
        if !tq::valid_record(r) { return None; }
        if r[16] != 2 || r[17] != 9 || r[18] != 3 { continue; }
        if found.is_some() { return None; }
        let id = u32::from_le_bytes(r[..4].try_into().ok()?);
        let value = &r[20..20 + usize::from(r[19])];
        found = Some((id, value));
    }
    found
}

/// 比较两次呈现回调产生的输入记录，要求写后逐字节等于目标正文。
/// SignatureRequired 仍代表拒绝写入，仅可在原值保持且目标不同的情况下成立。
pub fn clock_confirmed(status: ActionStatus, before: &[u8], after: &[u8], expected: &[u8]) -> bool {
    match status {
        ActionStatus::Ok => before != after && after == expected,
        ActionStatus::SignatureRequired => before == after && after != expected,
        _ => false,
    }
}

/// 只接受完整命令尾。auto 必须先从快照中解析为确切身份。
/// 返回值仅可供验签，绝不代表许可或已发送。
pub fn preflight<'a>(
    args: &[&'a str],
    seq: u32,
    mode: u8,
    signature: &[u8],
) -> Result<TextEdit<'a>, ActionStatus> {
    let ["--text-edit", node, text] = args else {
        return Err(ActionStatus::Unsupported);
    };
    if !node.bytes().all(|c| c.is_ascii_digit()) {
        return Err(ActionStatus::Unsupported);
    }
    let request = TextEdit::new(
        seq,
        node.parse().map_err(|_| ActionStatus::Unsupported)?,
        text,
    )?;
    if mode != 2 || signature.len() != 64 {
        return Err(ActionStatus::SignatureRequired);
    }
    Ok(request)
}

#[test]
fn clock_records_and_mutations() {
    let mut r = [0u8; tq::RECORD_LEN];
    r[0] = 8;
    r[12] = 20;
    r[14] = 10;
    r[16..25].copy_from_slice(b"\x02\x08\x01\x0512:00");
    assert_eq!(clock_record(&r, false), Some((8, &b"12:00"[..])));
    assert!(clock_record(&r, true).is_none());
    for (index, value) in [(16, 1), (17, 2), (18, 0), (18, 5), (19, 33)] {
        let mut bad = r;
        bad[index] = value;
        assert_eq!(clock_record(&bad, false), None);
    }
    assert!(clock_record(&r[..51], false).is_none());
    assert!(clock_record(&[r, r].concat(), false).is_none());
    r[17] = 2;
    assert_eq!(clock_record(&r, true), Some((8, &b"12:00"[..])));
    let ok = ActionStatus::Ok;
    let denied = ActionStatus::SignatureRequired;
    assert!(clock_confirmed(ok, b"a", b"b", b"b"));
    assert!(clock_confirmed(denied, b"a", b"a", b"b"));
    assert!(!clock_confirmed(ok, b"a", b"a", b"a"));
    assert!(!clock_confirmed(ok, b"a", b"x", b"b"));
    assert!(!clock_confirmed(denied, b"a", b"b", b"b"));
    assert!(!clock_confirmed(denied, b"b", b"b", b"b"));
}

#[test]
fn input_record_selects_only_focused_text_edit_and_allows_empty() {
    let mut r = [0u8; tq::RECORD_LEN];
    r[0] = 42;
    r[12] = 20;
    r[14] = 10;
    r[16..19].copy_from_slice(&[2, 9, 3]);
    assert_eq!(input_record(&r), Some((42, &b""[..])));
    assert!(clock_record(&r, false).is_none());

    let mut non_input = r;
    non_input[18] = 1;
    assert!(input_record(&non_input).is_none());
    let mut duplicate = r;
    duplicate[0] = 43;
    assert!(input_record(&[r, duplicate].concat()).is_none());

    let mut wrong_actions = r;
    wrong_actions[17] = 8;
    wrong_actions[19] = 1;
    wrong_actions[20] = b'x';
    assert!(input_record(&wrong_actions).is_none());
    assert_eq!(clock_record(&wrong_actions, false), Some((42, &b"x"[..])));
}

#[test]
fn cli_refuses_invalid_or_unauthorized_arguments() {
    let sig = [0; 64];
    let args = ["--text-edit", "21", "输入"];
    let req = preflight(&args, 4, 2, &sig).unwrap();
    assert_eq!((req.seq(), req.node_id(), req.text()), (4, 21, "输入"));
    for mode in [0, 1, 3, 255] {
        assert_eq!(
            preflight(&args, 4, mode, &sig).err(),
            Some(ActionStatus::SignatureRequired)
        );
    }
    for n in [0, 63, 65] {
        assert_eq!(
            preflight(&args, 4, 2, &[0; 65][..n]).err(),
            Some(ActionStatus::SignatureRequired)
        );
    }
    for bad in ["0", "", "auto", "+1", "4294967296"] {
        assert!(preflight(&[args[0], bad, "x"], 4, 2, &sig).is_err());
    }
    assert!(preflight(&args[..2], 4, 2, &sig).is_err());
    assert!(preflight(&[args[0], "21", "a", "--activate"], 4, 2, &sig).is_err());
    assert_eq!(
        preflight(&[args[0], "21", &"a".repeat(129)], 4, 2, &sig).err(),
        Some(ActionStatus::TextTooLong)
    );
}
