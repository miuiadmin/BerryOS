//! Boot snapshot. A child, endpoint or file alone is not a handshake.
//! Only svcmgr decides the verdict. No permanent buffer or extra wait slot.

use berry_svcctl::{product, ProductReadyState as State, ReadyDiag};

// P1 wire bit order, shared with berry_assemble.PROBE_KEYS. Multiple names
// may require the same probe. A bit with no instrumentation remains pending.
// The boot-only lookup can scan at most 32 words. Store the same space-free
// tokens as product::pack, without 16 pairs of fat pointers (512 B on LP64).
const PROBES: &[u8] = b"vblk storage:block mgmt-net mgmt:net \
    mgmt-serial mgmt:serial vnet net:stack \
    screen display:primary fsmgr storage:fs \
    devmgr svc:devmgr guifbd display:primary \
    gui-inputd input:route gui-wmd display:primary \
    watch-shell display:primary launcher display:primary \
    appd app:launch berry-power power:arbiter \
    svcmgr svc:base contract svc:probe";

fn probe(index: usize) -> Option<(&'static [u8], &'static [u8])> {
    let mut fields = PROBES.split(|&b| b == b' ');
    Some((fields.nth(index * 2)?, fields.next()?))
}

#[derive(Default, Clone, Copy)]
pub struct Observed {
    pub screen: bool,
    pub display: bool,
    pub wm: bool,
    pub input: bool,
    pub appd: bool,
    pub launcher: bool,
    pub block: bool,
    pub fs: bool,
    pub net: bool,
    pub shell: bool,
    pub devmgr: bool,
}

impl Observed {
    fn presence(self) -> u16 {
        // mgmt:net has no management daemon; bsh isn't a watch shell.
        // Power/other uninstrumented capabilities are pending, not absent.
        [self.block, false, self.shell, self.net, self.screen, self.fs, self.devmgr,
         self.display, self.input, self.wm, false, self.launcher, self.appd, true, true, true]
            .into_iter().rev().fold(0, |bits, on| bits << 1 | on as u16)
    }
}

fn contract<'a>(form: &[u8], bytes: &'a [u8]) -> Option<(u16, u16, &'a [u8], &'a [u8])> {
    // SHA-256(form LF body) | P1 | required LE16 | optional LE16 | board length | board | product.
    let body = bytes.get(32..)?;
    if form.is_empty() || body.len() < 9 || &body[..2] != b"P1" { return None; }
    let mut hash = berry_crypto::sha256::Sha256::new();
    hash.update(form);
    hash.update(b"\n");
    hash.update(body);
    let required = u16::from_le_bytes([body[2], body[3]]);
    let optional = u16::from_le_bytes([body[4], body[5]]);
    let end = 7 + body[6] as usize;
    if required == 0 || end == 7 || end >= body.len() || hash.finalize() != bytes[..32] { return None; }
    Some((required, optional, &body[7..end], &body[end..]))
}

/// Return the exact private processargs item and corresponding UART frame.
pub fn snapshot(form: &[u8], bytes: &[u8], obs: Observed, env: &mut [u8], line: &mut [u8])
    -> Option<(usize, usize)>
{
    let parsed = contract(form, bytes);
    let (required, optional, board, name) = parsed.unwrap_or((1 << 15, 0, b"unknown", b"unknown"));
    // Only self and the actual LBA0 round trip are proven at this point.
    let verified = (1 << 14) | obs.block as u16;
    let unready = required & !verified;
    let degraded = optional & !verified;
    let missing = unready & !obs.presence();
    // First hard absence, then unproven required, only then optional.
    let (state, bits) = if unready != 0 {
        (State::Unready, if missing != 0 { missing } else { unready })
    } else if degraded != 0 {
        (State::Degraded, degraded)
    } else {
        (State::Ready, 1 << 14)
    };
    let index = bits.trailing_zeros() as usize;
    let (target, cap) = probe(index)?;
    let diag = ReadyDiag::new(state, degraded as u32, 0, if state == State::Ready { b"" } else { target })?;
    let (label, reason, policy, detail): (&[u8], &[u8], &[u8], &[u8]) = match diag.state {
        State::Unready if missing == 0 => (b"UNREADY", b"PROBE_FAILED", b"required",
            if parsed.is_none() { b"bad_contract" } else { b"pending" }),
        State::Unready => (b"UNREADY", match index {
            0 | 3 | 4 => b"MISSING_REQUIRED_DEV",
            1 => b"MISSING_MGMT_NET",
            2 => b"MISSING_MGMT_SERIAL",
            _ => b"MISSING_REQUIRED_SVC",
        }, b"required", b"absent"),
        State::Degraded => (b"DEGRADED", b"OPTIONAL_DEGRADED", b"optional", b"unavailable"),
        State::Ready => (b"READY", b"OK", b"required", b"ok"),
        State::Booting => return None,
    };
    let presence = |on| -> &[u8] { if on { b"present" } else { b"absent" } };
    let n = product::pack(env, [
        label, name, board, reason, target, cap, policy, detail, if form.is_empty() { b"unknown" } else { form },
        presence(obs.screen), if obs.display { b"pending" } else { b"none" },
        presence(obs.appd), presence(obs.launcher), if obs.net { b"pending" } else { b"absent" },
    ])?;
    let start = product::PREFIX.len();
    line.get_mut(..start)?.copy_from_slice(product::PREFIX);
    let end = start + product::render(&env[product::ENV.len()..n], &mut line[start..])?;
    Some((n, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_probes_preserve_every_p1_target_and_capability() {
        let golden: [(&[u8], &[u8]); 16] = [
            (b"vblk", b"storage:block"), (b"mgmt-net", b"mgmt:net"),
            (b"mgmt-serial", b"mgmt:serial"), (b"vnet", b"net:stack"),
            (b"screen", b"display:primary"), (b"fsmgr", b"storage:fs"),
            (b"devmgr", b"svc:devmgr"), (b"guifbd", b"display:primary"),
            (b"gui-inputd", b"input:route"), (b"gui-wmd", b"display:primary"),
            (b"watch-shell", b"display:primary"), (b"launcher", b"display:primary"),
            (b"appd", b"app:launch"), (b"berry-power", b"power:arbiter"),
            (b"svcmgr", b"svc:base"), (b"contract", b"svc:probe"),
        ];
        for (i, pair) in golden.into_iter().enumerate() {
            assert_eq!(probe(i), Some(pair));
        }
        assert_eq!(probe(golden.len()), None);
    }

    fn run(form: &[u8], required: u16, optional: u16, obs: Observed) -> String {
        let mut body = b"P1".to_vec();
        body.extend(required.to_le_bytes());
        body.extend(optional.to_le_bytes());
        body.extend(b"\x09qemu-virt");
        let (declared, name): (&[u8], &[u8]) = match required {
            0xfbf1 => (b"desktop", b"berryos-qemu-rich"),
            0xe7f1 => (b"watch", b"berryos-qemu-watch"),
            _ => (b"server-headless", b"berryos-qemu-headless"),
        };
        body.extend(name);
        let mut hash = berry_crypto::sha256::Sha256::new();
        hash.update(declared);
        hash.update(b"\n");
        hash.update(&body);
        let data = [hash.finalize().as_slice(), &body].concat();
        let (mut env, mut line) = ([0; 230], [0; 256]);
        let (n, end) = snapshot(form, &data, obs, &mut env, &mut line).unwrap();
        let mut client = [0; 256];
        let len = product::render(&env[product::ENV.len()..n], &mut client).unwrap();
        assert_eq!(&client[..len], &line[product::PREFIX.len()..end]);
        String::from_utf8(line[..end].to_vec()).unwrap()
    }

    #[test]
    fn required_beats_optional_and_spawn_is_not_ready() {
        let obs = Observed { net: true, ..Observed::default() };
        let r = run(b"server-headless", 8, 2, obs);
        assert!(r.starts_with("READY_DIAG state=UNREADY ") && r.contains("detail=pending"));
        assert!(r.ends_with("screen=absent gpu=none appd=absent launcher=absent net=pending\n"));
        for (bit, reason) in [(1, "MISSING_MGMT_NET"), (2, "MISSING_MGMT_SERIAL"),
                              (0, "MISSING_REQUIRED_DEV"), (10, "MISSING_REQUIRED_SVC")] {
            let r = run(b"server-headless", 8 | 1 << bit, 0, obs);
            assert!(r.contains("state=UNREADY ") && r.contains(reason));
        }
    }

    #[test]
    fn only_confirmed_probes_can_reach_ready_or_degraded() {
        let obs = Observed { block: true, ..Observed::default() };
        assert!(run(b"server-headless", 0x4001, 0, obs).contains("state=READY "));
        assert!(run(b"server-headless", 0x4001, 2, obs).contains("state=DEGRADED "));
        for form in [b"watch".as_slice(), b""] {
            let bad = run(form, 0x4000, 0, obs);
            assert!(bad.contains("state=UNREADY ") && bad.contains("bad_contract"));
        }
    }

    #[test]
    fn packed_product_masks_keep_a_live_desktop_unproven() {
        // Golden P1 vectors shared with smoke-product-ready.py, not runtime defaults.
        let obs = Observed { screen: true, display: true, wm: true, input: true, launcher: true,
            appd: true, block: true, fs: true, shell: true, devmgr: true, net: true };
        let r = run(b"desktop", 0xfbf1, 0x8000, obs);
        assert!(r.contains("state=UNREADY ") && r.contains("reason=PROBE_FAILED "));
        assert!(r.contains("screen=present gpu=pending appd=present launcher=present"));
        assert!(run(b"watch", 0xe7f1, 0x8000, obs).contains("target=watch-shell "));
        let bare = Observed { devmgr: false, ..obs };
        assert!(run(b"server-headless", 0x406d, 2, bare).contains("target=devmgr "));
    }

    #[test]
    fn desktop_preload_needs_bound_required_probes_not_optional_or_inventory() {
        let mut body = *b"P1\0\0\xff\xff\x01bp";
        for missing in [0, 4, 7, 8, 9, 11, 12, 14] {
            body[2..4].copy_from_slice(&(u16::MAX ^ (1 << missing)).to_le_bytes());
            let mut hash = berry_crypto::sha256::Sha256::new();
            hash.update(b"desktop\n");
            hash.update(&body);
            let mut data = [hash.finalize().as_slice(), &body].concat();
            assert_eq!(desktop_required(b"desktop", &data), missing == 0);
            assert!(!desktop_required(b"server-headless", &data));
            data[0] ^= 1;
            assert!(!desktop_required(b"desktop", &data));
        }
    }
}

/// The x86 init image has only the fixed-window desktop backend. Require the
/// bound P1 probes (including appd: a shell slot alone is not berry-launcher).
#[cfg(any(test, all(target_arch = "x86_64", target_env = "musl")))]
pub fn desktop_required(form: &[u8], bytes: &[u8]) -> bool {
    const MASK: u32 = (1 << 4) | (7 << 7) | (3 << 11) | (1 << 14);
    form == b"desktop" && contract(form, bytes).is_some_and(|(required, _, _, _)| required & MASK == MASK)
}
