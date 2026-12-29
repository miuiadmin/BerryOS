//! SEM-A2：验证显式授予的动作域，不信任客户端携带的锚。
use berry_guiproto::tree_query::{ActionStatus, Adjust, TextEdit, TEXT_EDIT_MESSAGE_MAX};
use berry_guiproto::tree_query::swipe::{Motion, Status, Swipe};

/// 原 2+公钥仅能调整页；2t+公钥仅能改诊断时钟。非法前缀或长度无权。
pub fn anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix('2')?)
}

pub fn clock_anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix("2t")?)
}

pub fn search_anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix("2s")?)
}

pub fn swipe_anchor(mode: &str) -> Option<[u8; 32]> {
    decode_key(mode.strip_prefix("2w")?)
}

pub fn frame_hash(frame: u64, p0: &[u8]) -> [u8; 32] {
    let mut hash = berry_crypto::sha256::Sha256::new();
    hash.update(&frame.to_le_bytes());
    hash.update(p0);
    hash.finalize()
}

/// The grant, signed page and request, last successfully published frame and
/// fresh live tree must *all* match. A newer presentation clears `published`.
pub fn authorize_swipe(
    key: Option<&[u8; 32]>, req: Swipe, page: u8, signature: &[u8; 64],
    published: Option<(u64, [u8; 32])>, live: &[u8],
) -> Result<Motion, Status> {
    let pk = key.ok_or(Status::SignatureRequired)?;
    if !berry_crypto::ed25519::verify(pk, signature, &req.message(page)) {
        return Err(Status::SignatureRequired);
    }
    if published != Some((req.frame_id, req.frame_sha256)) || live.is_empty()
        || frame_hash(req.frame_id, live) != req.frame_sha256 {
        return Err(Status::StaleFrame);
    }
    req.motion().ok_or(Status::MotionOutOfRange)
}

// 节点号可能随建树次序复用，签名域还必须独立于诊断时钟。
const SEARCH: &[u8] = b"berry.search.v1\0";

pub fn authorize_search(pk: &[u8; 32], req: TextEdit<'_>, page: u8, signature: &[u8]) -> Result<(), ActionStatus> {
    let denied = ActionStatus::SignatureRequired;
    let sig = signature.try_into().map_err(|_| denied)?;
    let mut msg = [0; TEXT_EDIT_MESSAGE_MAX];
    let frame = req.message(page, &mut msg);
    let mut signed = [0; SEARCH.len() + TEXT_EDIT_MESSAGE_MAX];
    let end = SEARCH.len() + frame.len();
    signed[..SEARCH.len()].copy_from_slice(SEARCH);
    signed[SEARCH.len()..end].copy_from_slice(frame);
    berry_crypto::ed25519::verify(pk, sig, &signed[..end]).then_some(()).ok_or(denied)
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
    fn swipe_requires_separate_key_and_both_published_and_live_digest() {
        use berry_guiproto::tree_query::swipe::Direction;
        let sk = [25; 32];
        let pk = public_key(&sk);
        let hex: String = pk.iter().map(|b| format!("{b:02x}")).collect();
        let mode = format!("2w{hex}");
        assert_eq!(swipe_anchor(&mode), Some(pk));
        assert_eq!((anchor(&mode), clock_anchor(&mode), search_anchor(&mode)), (None, None, None));
        for other in ["2", "2s", "2t", "activate", "1"] {
            assert_eq!(swipe_anchor(&format!("{other}{hex}")), None);
        }
        let p0 = [1; 52];
        let req = Swipe { seq: 4, node_id: 21, frame_id: 4, frame_sha256: frame_hash(4, &p0),
            direction: Direction::Left, distance_permille: 600, duration_ms: 120 };
        let published = Some((4, req.frame_sha256));
        let sig = sign(&sk, &req.message(0));
        let grant = Some(&pk);
        let check = |r, sig, frame, live: &[u8]| authorize_swipe(grant, r, 0, sig, frame, live);
        assert_eq!(check(req, &sig, published, &p0), Ok(req.motion().unwrap()));
        for frame in [None, Some((5, req.frame_sha256)), Some((4, [0; 32]))] {
            assert_eq!(check(req, &sig, frame, &p0), Err(Status::StaleFrame));
        }
        assert_eq!(check(req, &sig, published, &[2; 52]), Err(Status::StaleFrame));
        let denied = Err(Status::SignatureRequired);
        assert_eq!(authorize_swipe(None, req, 0, &sig, published, &p0), denied);
        assert_eq!(authorize_swipe(grant, req, 1, &sig, published, &p0), denied);
        for r in [Swipe { node_id: 22, ..req }, Swipe { frame_id: 3, ..req },
                  Swipe { direction: Direction::Right, ..req }, Swipe { duration_ms: 121, ..req }] {
            assert_eq!(check(r, &sig, published, &p0), denied);
        }
        let too_far = Swipe { distance_permille: 751, ..req };
        assert_eq!(check(too_far, &sign(&sk, &too_far.message(0)), published, &p0), Err(Status::MotionOutOfRange));
    }

    #[test]
    fn search_is_not_a_clock_grant() {
        let sk = [19; 32];
        let pk = public_key(&sk);
        let hex: String = pk.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(search_anchor(&format!("2s{hex}")), Some(pk));
        assert_eq!(clock_anchor(&format!("2s{hex}")), None);
        assert_eq!(search_anchor(&format!("2t{hex}")), None);
        let req = TextEdit::new(4, 8, "应用").unwrap();
        let mut buf = [0; TEXT_EDIT_MESSAGE_MAX];
        let msg = req.message(0, &mut buf);
        let sig = sign(&sk, &[SEARCH, msg].concat());
        assert!(authorize_search(&pk, req, 0, &sig).is_ok());
        assert!(authorize_search(&pk, req, 1, &sig).is_err());
        assert!(authorize_search(&pk, req, 0, &sign(&sk, msg)).is_err());
        assert!(authorize_clock(Some(&pk), req, 0, &sig).is_err());
    }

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
