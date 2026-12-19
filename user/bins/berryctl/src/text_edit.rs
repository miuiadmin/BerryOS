//! 仅供宿主预检。参数不传入签名或授权档；它们只能来自独立的会话上下文。
use berry_guiproto::tree_query::{ActionStatus, TextEdit};

/// 只接受完整命令尾。没有真实编辑控件，不猜测 auto 的目标。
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
