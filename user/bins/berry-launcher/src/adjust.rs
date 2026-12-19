//! SEM-A2：只验证桌面翻页的域隔离签名，不信任客户端携带的锚。
use berry_guiproto::tree_query::{ActionStatus, Adjust};

/// 仅 svcmgr 生产会话能提供模式 2 与原始公钥的十六进制组合。
pub fn anchor(mode: &str) -> Option<[u8; 32]> {
    let hex = mode.strip_prefix('2')?.as_bytes();
    if hex.len() != 64 { return None; }
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    let mut pk = [0; 32];
    for (out, pair) in pk.iter_mut().zip(hex.chunks_exact(2)) {
        *out = digit(pair[0])? * 16 + digit(pair[1])?;
    }
    Some(pk)
}

pub fn authorize(key: Option<&[u8; 32]>, req: Adjust, page: u8, signature: &[u8]) -> Result<(), ActionStatus> {
    let denied = ActionStatus::SignatureRequired;
    let pk = key.ok_or(denied)?;
    let sig = signature.try_into().map_err(|_| denied)?;
    if req.encode().is_none() || !berry_crypto::ed25519::verify(pk, sig, &req.message(page)) {
        return Err(denied);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_crypto::ed25519::{sign, public_key};

    #[test]
    fn signed_adjust_requires_capability_and_exact_message() {
        let key = [9; 32];
        let pk = public_key(&key);
        let req = Adjust { seq: 4, node_id: 17, delta: 1 };
        let mut sig = sign(&key, &req.message(0));
        let denied = Err(ActionStatus::SignatureRequired);
        assert_eq!(authorize(Some(&pk), req, 0, &sig), Ok(()));
        for mode in ["1", "activate", "2", "", "2bad"] {
            assert_eq!(authorize(anchor(mode).as_ref(), req, 0, &sig), denied);
        }
        assert_eq!(authorize(Some(&pk), req, 1, &sig), denied);
        for changed in [Adjust { delta: -1, ..req }, Adjust { seq: 5, ..req }, Adjust { node_id: 18, ..req }] {
            assert_eq!(authorize(Some(&pk), changed, 0, &sig), denied);
        }
        assert_eq!(authorize(Some(&pk), req, 0, &sig[..63]), denied);
        sig[0] ^= 1;
        assert_eq!(authorize(Some(&pk), req, 0, &sig), denied);
    }
}
