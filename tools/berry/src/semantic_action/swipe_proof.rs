//! Offline cross-check of a production-form TS capture. Signature provenance
//! is relative to the supplied public key; serial logs are not attestations.
use super::{read, semantic_snapshot, sha256_hex, BerryError, Path, Result};
use berry_guiproto::tree_query::swipe::{Direction, Swipe, SIGNED_LEN};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize)]
struct Frame<'a> {
    frame_id: u64,
    node_id: u32,
    page: u8,
    frame_sha256: &'a str,
    p0_sha256: &'a str,
}

fn frame<'a>(line: &'a str) -> Option<Frame<'a>> {
    let re = Regex::new(r"^eco: ts frame=([1-9][0-9]*) node=([1-9][0-9]*) page=([0-3]) sha256=([a-f0-9]{64}) p0=([a-f0-9]{64})$").ok()?;
    let (_, [id, node, page, numbered, content]) = re.captures(line)?.extract();
    Some(Frame {
        frame_id: id.parse().ok()?,
        node_id: node.parse().ok()?,
        page: page.parse().ok()?,
        frame_sha256: numbered,
        p0_sha256: content,
    })
}

fn verify(serial: &[u8], signed: &[u8], key: &[u8]) -> Option<Value> {
    let (raw, sig) = signed.split_last_chunk::<64>()?;
    let req = Swipe::parse(raw)?;
    let key = key.try_into().ok()?;
    let text = String::from_utf8_lossy(serial);
    if req.seq != 4
        || [
            "SEMTREE",
            "SEMFRAME",
            "SEMDISPATCH",
            "GUI8.SMK",
            "PANIC",
            "panic",
            "eco: tq error",
            "tadj",
            ": tte ",
            "ta node=",
            "tf node=",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    {
        return None;
    }

    // Both outputs pass through the console. Each producer is ordered, but
    // the supervisor may forward berryctl's stdout after the launcher line.
    let lines: Vec<_> = text.lines().collect();
    let unique = |prefix: &str| {
        let mut hits = lines.iter().enumerate().filter_map(|(i, line)| {
            let start = line.find(prefix)?;
            Some((i, &line[start..]))
        });
        let hit = hits.next()?;
        (hits.next().is_none() && text.matches(prefix).count() == 1).then_some(hit)
    };
    let exact = |line: &str| {
        let (i, full) = unique(line)?;
        (line == full).then_some(i)
    };
    let armed = exact("eco: tq prod armed")?;
    let launch = exact("LAUNCH ok")?;
    let (q1, first) = unique("eco: tq seq=1 tree=1 frame=")?;
    let initial = first
        .strip_prefix("eco: tq seq=1 tree=1 frame=")?
        .strip_suffix(" entries=14")?
        .parse::<u64>()
        .ok()?;
    let small = exact("eco: tq seq=2 small required=728 unchanged")?;
    let (q3, read) = unique("eco: tq seq=3 tree=2 frame=")?;
    let (q5, again) = unique("eco: tq seq=5 tree=3 frame=")?;
    let client = exact("berryctl: tree-query done rounds=3 probe=103")?;
    let done = exact("eco: tq done")?;
    let mut frames = lines.iter().enumerate().filter_map(|(i, line)| {
        let pos = line.find("eco: ts frame=")?;
        Some((i, frame(&line[pos..])?))
    });
    let (a, before) = frames.next()?;
    let (b, after) = frames.next()?;
    let (guest, dispatch) = unique("launcher: ts node=")?;
    let (reply, answer) = unique("eco: ts node=")?;
    if !(armed <= launch
        && launch < q1
        && q1 < small
        && small < q3
        && q3 < a
        && a < reply
        && reply < q5
        && q5 < b
        && b < client
        && client < done
        && launch < guest
        && guest < q5)
        || text.matches(": ts ").count() != 4
        || text.matches("eco: tq seq=").count() != 4
        || initial <= 1
        || initial >= before.frame_id
        || before.frame_id >= after.frame_id
        || before.frame_sha256 == after.frame_sha256
        || before.page != 0
        || read != format!("eco: tq seq=3 tree=2 frame={} entries=14", before.frame_id)
    {
        return None;
    }
    let entries = again
        .strip_prefix(&format!(
            "eco: tq seq=5 tree=3 frame={} entries=",
            after.frame_id
        ))?
        .parse::<usize>()
        .ok()?;
    let signed_ok = berry_crypto::ed25519::verify(key, sig, &req.message(before.page));
    let hash: String = req
        .frame_sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let status = if !signed_ok {
        "SignatureRequired"
    } else if req.frame_id != before.frame_id || hash != before.frame_sha256 {
        "StaleFrame"
    } else if req.motion().is_none() {
        "MotionOutOfRange"
    } else if req.node_id != before.node_id {
        "NoSuchNode"
    } else {
        "Ok"
    };
    let accepted = status == "Ok";
    let bound = if accepted { before.node_id } else { 0 };
    let vx = dispatch
        .strip_prefix(&format!(
            "launcher: ts node={} {status} bound={bound} vx=",
            req.node_id
        ))?
        .parse::<i32>()
        .ok()?;
    if answer != format!("eco: ts node={} status={status}", req.node_id)
        || !(1..=40).contains(&entries)
    {
        return None;
    }
    if accepted {
        if req.direction != Direction::Left
            || !(-32768..0).contains(&vx)
            || after.page != 1
            || after.node_id == before.node_id
            || before.p0_sha256 == after.p0_sha256
        {
            return None;
        }
    } else if vx != 0
        || after.page != before.page
        || after.node_id != before.node_id
        || entries != 14
        || after.p0_sha256 != before.p0_sha256
    {
        return None;
    }
    Some(json!({
        "schema":"berry.semantic-swipe-proof.v1", "source":"signed-tree-query-log",
        "dispatch":"node-id", "capability":"swipe", "node_id":req.node_id, "seq":req.seq,
        "direction":if req.direction == Direction::Left {"left"} else {"right"},
        "distance_permille":req.distance_permille, "duration_ms":req.duration_ms, "release_vx":vx,
        "bound_node": bound,
        "signature_valid":signed_ok, "status":status, "guest_dispatch":accepted,
        "before":before, "after":after, "log_sha256":sha256_hex(serial),
        "signed_sha256":sha256_hex(signed), "key_sha256":sha256_hex(key),
    }))
}

pub fn run(log: &Path, signed: &Path, key: &Path, json_mode: bool) -> Result<()> {
    let log = read(log, 1024 * 1024, "tree-query serial")?;
    let signed = read(signed, SIGNED_LEN, "signed swipe")?;
    let key = read(key, 32, "public key")?;
    let report = verify(&log, &signed, &key)
        .ok_or_else(|| BerryError::protocol("inconsistent swipe evidence"))?;
    semantic_snapshot::print_report(report, json_mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_crypto::ed25519::{public_key, sign};
    use berry_guiproto::tree_query::swipe::FRAME_LEN;

    #[test]
    fn verify_binds_both_receipts_motion_and_content_not_just_fresh_numbers() {
        let sk = [9; 32];
        let pk = public_key(&sk);
        let req = Swipe {
            seq: 4,
            node_id: 21,
            frame_id: 4,
            frame_sha256: [0xab; 32],
            direction: Direction::Left,
            distance_permille: 600,
            duration_ms: 120,
        };
        let mut signed = [0; SIGNED_LEN];
        signed[..FRAME_LEN].copy_from_slice(&req.encode().unwrap());
        signed[FRAME_LEN..].copy_from_slice(&sign(&sk, &req.message(0)));
        let log = format!(
            "eco: tq prod armed\nLAUNCH ok\n\
            eco: tq seq=1 tree=1 frame=2 entries=14\n\
            eco: tq seq=2 small required=728 unchanged\n\
            eco: tq seq=3 tree=2 frame=4 entries=14\n\
            eco: ts frame=4 node=21 page=0 sha256={} p0={}\n\
            launcher: ts node=21 Ok bound=21 vx=-7000\n\
            eco: ts node=21 status=Ok\n\
            eco: tq seq=5 tree=3 frame=20 entries=14\n\
            eco: ts frame=20 node=22 page=1 sha256={} p0={}\n\
            berryctl: tree-query done rounds=3 probe=103\neco: tq done\n",
            "ab".repeat(32),
            "11".repeat(32),
            "cd".repeat(32),
            "22".repeat(32)
        );
        assert!(verify(log.as_bytes(), &signed, &pk).is_some());
        for (old, new) in [
            ("vx=-7000", "vx=0"),
            ("bound=21", "bound=22"),
            ("page=1", "page=0"),
            ("node=22", "node=21"),
            ("node=21 Ok", "node=20 Ok"),
            ("frame=20", "frame=4"),
            ("abab", "cdef"),
            ("2222", "1111"),
            ("status=Ok", "status=StaleFrame"),
            ("LAUNCH ok", "LAUNCH ok\nSEMTREE"),
            ("eco: tq done", "eco: tq done\neco: ts frame="),
        ] {
            assert!(
                verify(log.replace(old, new).as_bytes(), &signed, &pk).is_none(),
                "{old}"
            );
        }
        signed[FRAME_LEN] ^= 1;
        assert!(verify(log.as_bytes(), &signed, &pk).is_none());
        let rejected = log
            .replace("Ok", "SignatureRequired")
            .replace("bound=21", "bound=0")
            .replace("-7000", "0")
            .replace("node=22 page=1", "node=21 page=0")
            .replace("2222", "1111");
        assert!(verify(rejected.as_bytes(), &signed, &pk).is_some());
        assert!(verify(
            rejected
                .replace("p0=11", "p0=22")
                .replacen("p0=22", "p0=11", 1)
                .as_bytes(),
            &signed,
            &pk
        )
        .is_none());
    }
}
