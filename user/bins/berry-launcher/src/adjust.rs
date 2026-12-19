//! SEM-A2：验证显式授予的动作域，不信任客户端携带的锚。
use berry_guiproto::tree_query::{ActionStatus, Adjust, TextEdit, TEXT_EDIT_MESSAGE_MAX};

/// 原 2+公钥仅能调整页；2t+公钥仅能改诊断时钟。非法前缀或长度无权。
pub fn anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix('2')?)
}

pub fn clock_anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix("2t")?)
}

fn decode_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.as_bytes();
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

pub fn authorize_clock(key: Option<&[u8; 32]>, req: TextEdit<'_>, page: u8, signature: &[u8]) -> Result<(), ActionStatus> {
    let denied = ActionStatus::SignatureRequired;
    let pk = key.ok_or(denied)?;
    let sig = signature.try_into().map_err(|_| denied)?;
    let mut msg = [0; TEXT_EDIT_MESSAGE_MAX];
    if !berry_crypto::ed25519::verify(pk, sig, req.message(page, &mut msg)) { return Err(denied); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_crypto::ed25519::{sign, public_key};

    #[test]
    fn text_edit_requires_clock_grant_and_bound_frame() {
        let key = [17; 32];
        let pk = public_key(&key);
        let hex: String = pk.iter().map(|b| format!("{b:02x}")).collect();
        let grant = format!("2t{hex}");
        let clock = clock_anchor(&grant);
        assert_eq!(clock, Some(pk));
        assert!(anchor(&grant).is_none());
        let req = TextEdit::new(4, 8, "12:01").unwrap();
        let sig = sign(&key, req.message(0, &mut [0; TEXT_EDIT_MESSAGE_MAX]));
        let denied = Err(ActionStatus::SignatureRequired);
        assert_eq!(authorize_clock(clock.as_ref(), req, 0, &sig), Ok(()));
        for mode in ["1", "activate", "2t", &format!("2{hex}"), &format!("2t{hex}0")] {
            assert_eq!(authorize_clock(clock_anchor(mode).as_ref(), req, 0, &sig), denied);
        }
        for other in [TextEdit::new(4, 8, "12:02"), TextEdit::new(4, 7, "12:01"), TextEdit::new(5, 8, "12:01")] {
            assert_eq!(authorize_clock(clock.as_ref(), other.unwrap(), 0, &sig), denied);
        }
        let adjust = Adjust { seq: 4, node_id: 8, delta: 1 };
        let wrong = sign(&key, &adjust.message(0));
        for invalid in [&wrong[..], &sig[..63], &[0; 65][..]] {
            assert_eq!(authorize_clock(clock.as_ref(), req, 0, invalid), denied);
        }
        assert_eq!(authorize_clock(clock.as_ref(), req, 1, &sig), denied);
        assert_eq!(authorize(Some(&pk), adjust, 0, &sig), denied);
    }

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
