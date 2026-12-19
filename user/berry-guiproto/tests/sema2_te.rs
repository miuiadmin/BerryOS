//! 宿主配对合同：客户端预检、服务端解析及验签。无客机依赖，不输出文本或签名。
#[path = "../../bins/berryctl/src/text_edit.rs"]
mod cli;
use berry_crypto::ed25519::{public_key, sign, verify};
use berry_guiproto::tree_query::{ActionStatus, Adjust, TextEdit, TEXT_EDIT_FRAME_MAX};

// mode 与可信公钥由会话提供；不读取请求自带的授权声明。
fn authorize(
    mode: u8,
    pk: Option<&[u8; 32]>,
    req: TextEdit<'_>,
    page: u8,
    sig: &[u8],
) -> ActionStatus {
    if let (2, Some(pk), Ok(sig)) = (mode, pk, sig.try_into()) {
        if verify(pk, sig, req.message(page, &mut [0; 160])) {
            return ActionStatus::Ok;
        }
    }
    ActionStatus::SignatureRequired
}

#[test]
fn signed_host_contract() {
    let key = [19; 32];
    let pk = public_key(&key);
    // 手写规范向量独立于编码器，避免两侧同时漂移仍绿。
    let golden = b"BerryTextEdit-v1:\x03TE\x01\x00\x04\0\0\0\x15\0\0\0\x03\0abc";
    let sig = sign(&key, golden);
    let args = ["--text-edit", "21", "abc"];
    let req = cli::preflight(&args, 4, 2, &sig).unwrap();
    let mut buf = [0; TEXT_EDIT_FRAME_MAX];
    let recv = TextEdit::parse(req.encode(&mut buf)).unwrap();
    assert_eq!(recv.message(3, &mut [0; 160]), golden);
    let status = authorize(2, Some(&pk), recv, 3, &sig);
    assert_eq!(
        req.parse_reply(&recv.reply(status).unwrap()),
        Some(ActionStatus::Ok)
    );
    let denied = ActionStatus::SignatureRequired;
    for mode in [0, 1, 3, 255] {
        assert_eq!(authorize(mode, Some(&pk), recv, 3, &sig), denied);
    }
    assert_eq!(authorize(2, None, recv, 3, &sig), denied);
    assert_eq!(authorize(2, Some(&pk), recv, 2, &sig), denied);
    for (seq, node, text) in [
        (5, 21, "abc"),
        (4, 22, "abc"),
        (4, 21, "abd"),
        (4, 21, "abcd"),
    ] {
        assert_eq!(
            authorize(
                2,
                Some(&pk),
                TextEdit::new(seq, node, text).unwrap(),
                3,
                &sig
            ),
            denied
        );
    }
    let adjust_sig = sign(
        &key,
        &Adjust {
            seq: 4,
            node_id: 21,
            delta: 1,
        }
        .message(3),
    );
    let mut bad = sig;
    bad[4] ^= 1;
    for invalid in [&bad[..], &adjust_sig, &sig[..63], &[], &[0; 65]] {
        assert_eq!(authorize(2, Some(&pk), recv, 3, invalid), denied);
    }
    assert_eq!(cli::preflight(&args, 4, 2, &[]).err(), Some(denied));
    assert_eq!(cli::preflight(&args, 4, 1, &sig).err(), Some(denied));
    println!(
        r#"{{"schema":"berry.sema2-te.v1","scope":"host-only","protocol":"TE-v1","frame_bytes":{},"signature":"ed25519","signed":"ok","tampered":"signature-required","disabled":"signature-required","guest_dispatch":false}}"#,
        golden.len() - 18
    );
}
