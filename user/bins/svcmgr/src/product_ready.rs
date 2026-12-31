//! Boot snapshot. A child, endpoint or file alone is not a handshake.
//! Only svcmgr decides the verdict. No permanent buffer or extra wait slot.

use berry_svcctl::{product, ProductReadyState as State, ReadyDiag};

// P2 appends to P1 bit order, shared with berry_assemble.PROBE_KEYS. Multiple names
// may require the same probe. A bit with no instrumentation remains pending.
// Boot-only lookup: pack the tokens instead of retaining pairs of fat pointers.
const PROBES: &[u8] = b"vblk storage:block mgmt-net mgmt:net \
    mgmt-serial mgmt:serial vnet net:stack \
    screen display:primary fsmgr storage:fs \
    devmgr svc:devmgr guifbd display:primary \
    gui-inputd input:route gui-wmd display:primary \
    watch-shell display:primary launcher display:primary \
    appd app:launch berry-power power:arbiter \
    svcmgr svc:base contract svc:probe \
    berry-thermal thermal:arbiter touch input:touch crown input:crown \
    keyboard input:keyboard pointer input:pointer";

const PROBE_COUNT: usize = 21;

/// A signed desktop gesture additionally requires the kernel's real framebuffer
/// slot and explicit, canonical sysver form. No legacy/unknown form fallback.
pub fn swipe_desktop(form: &[u8; berry_svcctl::FORM_CAP], screen: bool) -> bool {
    screen && form == b"desktop\0\0\0\0\0\0\0\0\0"
}

fn probe(index: usize) -> Option<(&'static [u8], &'static [u8])> {
    let mut fields = PROBES.split(|&b| b == b' ');
    Some((fields.nth(index * 2)?, fields.next()?))
}

/// One boot only. A peer must reply on its own channel, not just be packaged.
#[derive(Default, Clone, Copy)]
pub struct Confirmed {
    pub fs: bool,
    pub net: bool,
    pub serial: bool,
    pub power: bool,
    pub thermal: bool,
    /// gui-inputd's private ACK: calibrated absolute, keyboard, relative.
    pub inputs: u8,
    pub watch: bool,
    pub launcher: bool,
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
    pub ok: Confirmed,
    /// Desktop-only sticky runtime verdict. Watch keeps the original shape.
    #[cfg(not(feature = "watch-semantic-consumer"))]
    pub selfheal_unready: bool,
}

impl Observed {
    fn inputs(self) -> u32 {
        if !self.input || self.ok.inputs > 7 { return 0; }
        let bits = self.ok.inputs as u32;
        // Bit 18 is the crown, never inferred from an external device.
        (bits & 1) << 17 | (bits & 6) << 18
    }

    fn presence(self) -> u32 {
        // No network management daemon or crown provider yet. Unknown
        // claims are pending, never verified (including P1's shared bit 15).
        [self.block, false, self.shell, self.net, self.screen, self.fs, self.devmgr,
         self.display, self.input, self.wm, self.ok.watch, self.launcher, self.appd,
         self.ok.power, true, true, self.ok.thermal]
            .into_iter().rev().fold(self.inputs() >> 17, |bits, on| bits << 1 | on as u32)
    }

    fn verified(self, form: &[u8]) -> u32 {
        // Both ACKs follow WM setup, input, frame callback and buffer return.
        // The launcher's also requires a complete nonempty APP_LIST reply.
        // A frame ACK is shape-bound: a Watch ACK cannot stand in for a
        // launcher form, and a launcher ACK cannot stand in for Watch. The
        // process/presence bits remain independent so a wrong ACK is reported
        // as unproven rather than being mistaken for a missing process.
        let ok = self.ok;
        let launcher = ok.launcher && self.launcher && self.appd;
        let watch = ok.watch;
        let launcher_form = form == b"desktop" || form == b"phone" || form == b"tablet";
        let frame_ack = match form {
            b"watch" => watch,
            b"desktop" | b"phone" | b"tablet" => launcher,
            _ => false,
        };
        let frame = frame_ack && self.screen && self.display && self.wm;
        let route = frame && self.input;
        [self.block, false, self.shell && ok.serial, self.net && ok.net, frame,
         self.fs && ok.fs, self.devmgr, frame, route, frame,
         route && form == b"watch" && watch,
         route && launcher_form && launcher,
         launcher_form && launcher, ok.power, true, false,
         ok.thermal]
            .into_iter().rev().fold(self.inputs() >> 17, |bits, on| bits << 1 | on as u32)
    }
}

fn contract<'a>(form: &[u8], bytes: &'a [u8]) -> Option<(u32, u32, &'a [u8], &'a [u8])> {
    // SHA-256(form LF body) | version | required + optional | board length | board | product.
    let body = bytes.get(32..)?;
    if form.is_empty() { return None; }
    let (required, optional, tail) = match body {
        [b'P', b'1', a,b,c,d, rest @ ..] =>
            (u16::from_le_bytes([*a,*b]) as u32, u16::from_le_bytes([*c,*d]) as u32, rest),
        [b'P', b'2', a,b,c,d,e,f,g,h, rest @ ..] =>
            (u32::from_le_bytes([*a,*b,*c,*d]), u32::from_le_bytes([*e,*f,*g,*h]), rest),
        _ => return None,
    };
    let (&len, ids) = tail.split_first()?;
    let end = len as usize;
    if required == 0 || end == 0 || end >= ids.len() || (required | optional) >> PROBE_COUNT != 0 {
        return None;
    }
    let mut hash = berry_crypto::sha256::Sha256::new();
    hash.update(form);
    hash.update(b"\n");
    hash.update(body);
    if hash.finalize() != bytes[..32] { return None; }
    Some((required, optional, &ids[..end], &ids[end..]))
}

/// Return the exact private processargs item and corresponding UART frame.
pub fn snapshot(form: &[u8], bytes: &[u8], obs: Observed, env: &mut [u8], line: &mut [u8])
    -> Option<(usize, usize)>
{
    let parsed = contract(form, bytes);
    let (required, optional, board, name) = parsed.unwrap_or((1 << 15, 0, b"unknown", b"unknown"));
    let verified = obs.verified(form);
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let selfheal_flag = u32::from(obs.selfheal_unready);
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let unready = {
        let mask = selfheal_flag << PROBE_COUNT;
        (required & !verified) & !(0u32.wrapping_sub(selfheal_flag)) | mask
    };
    #[cfg(feature = "watch-semantic-consumer")]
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
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let (target, cap) = if index == PROBE_COUNT { (b"desktop".as_slice(), b"display:primary".as_slice()) }
        else { probe(index)? };
    #[cfg(feature = "watch-semantic-consumer")]
    let (target, cap) = probe(index)?;
    let diag = ReadyDiag::new(state, degraded, 0, if state == State::Ready { b"" } else { target })?;
    let (label, reason, policy, detail): (&[u8], &[u8], &[u8], &[u8]) = match diag.state {
        State::Unready if missing == 0 => (b"UNREADY", b"PROBE_FAILED", b"required",
            if parsed.is_none() { b"bad_contract" } else { b"pending" }),
        #[cfg(not(feature = "watch-semantic-consumer"))]
        State::Unready => {
            let (why, detail): (&[u8], &[u8]) = match index {
                PROBE_COUNT => (b"DESKTOP_SELFHEAL", b"retry-exhausted"),
                0 | 3 | 4 | 17..=20 => (b"MISSING_REQUIRED_DEV", b"absent"),
                1 => (b"MISSING_MGMT_NET", b"absent"),
                2 => (b"MISSING_MGMT_SERIAL", b"absent"),
                _ => (b"MISSING_REQUIRED_SVC", b"absent"),
            };
            (b"UNREADY", why, b"required", detail)
        },
        #[cfg(feature = "watch-semantic-consumer")]
        State::Unready => (b"UNREADY", match index {
            0 | 3 | 4 | 17..=20 => b"MISSING_REQUIRED_DEV",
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
        presence(obs.screen), if verified & (1 << 7) != 0 { b"ok" } else if obs.display { b"pending" } else { b"none" },
        presence(obs.appd), presence(obs.launcher), if verified & 8 != 0 { b"ok" } else if obs.net { b"pending" } else { b"absent" },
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
    fn packed_probes_preserve_all_targets() {
        let golden: [(&[u8], &[u8]); PROBE_COUNT] = [
            (b"vblk", b"storage:block"), (b"mgmt-net", b"mgmt:net"),
            (b"mgmt-serial", b"mgmt:serial"), (b"vnet", b"net:stack"),
            (b"screen", b"display:primary"), (b"fsmgr", b"storage:fs"),
            (b"devmgr", b"svc:devmgr"), (b"guifbd", b"display:primary"),
            (b"gui-inputd", b"input:route"), (b"gui-wmd", b"display:primary"),
            (b"watch-shell", b"display:primary"), (b"launcher", b"display:primary"),
            (b"appd", b"app:launch"), (b"berry-power", b"power:arbiter"),
            (b"svcmgr", b"svc:base"), (b"contract", b"svc:probe"),
            (b"berry-thermal", b"thermal:arbiter"), (b"touch", b"input:touch"),
            (b"crown", b"input:crown"), (b"keyboard", b"input:keyboard"),
            (b"pointer", b"input:pointer"),
        ];
        for (i, (target, cap)) in golden.into_iter().enumerate() {
            assert_eq!(probe(i), Some((target, cap)));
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

    fn run_p2(form: &[u8], required: u32, optional: u32, obs: Observed) -> String {
        let mut body = b"P2".to_vec();
        body.extend(required.to_le_bytes());
        body.extend(optional.to_le_bytes());
        body.extend(b"\x09qemu-virtberryos-qemu-");
        body.extend(form);
        let mut hash = berry_crypto::sha256::Sha256::new();
        hash.update(form);
        hash.update(b"\n");
        hash.update(&body);
        let contract = [hash.finalize().as_slice(), &body].concat();
        let mut env = [0; 230];
        let mut line = [0; 256];
        let (_, end) = snapshot(form, &contract, obs, &mut env, &mut line).unwrap();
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

    #[cfg(not(feature = "watch-semantic-consumer"))]
    #[test]
    fn runtime_selfheal_forces_one_stable_unready_reason() {
        let mut body = b"P1".to_vec();
        body.extend(0xfbf1_u16.to_le_bytes());
        body.extend(0_u16.to_le_bytes());
        body.extend(b"\x09qemu-virtberryos-qemu-rich");
        let mut hash = berry_crypto::sha256::Sha256::new();
        hash.update(b"desktop\n");
        hash.update(&body);
        let contract = [hash.finalize().as_slice(), &body].concat();
        let mut env = [0; 230];
        let mut line = [0; 256];
        let (_, end) = snapshot(
            b"desktop", &contract,
            Observed { selfheal_unready: true, ..Observed::default() },
            &mut env, &mut line,
        ).unwrap();
        let rendered = core::str::from_utf8(&line[..end]).unwrap();
        assert!(rendered.contains("state=UNREADY"));
        assert!(rendered.contains("reason=DESKTOP_SELFHEAL"), "{rendered}");
        assert!(rendered.contains("detail=retry-exhausted"));
    }

    #[test]
    fn packed_product_masks_keep_a_live_desktop_unproven() {
        // Golden P1 vectors shared with smoke-product-ready.py, not runtime defaults.
        let obs = Observed { screen: true, display: true, wm: true, input: true, launcher: true,
            appd: true, block: true, fs: true, shell: true, devmgr: true, net: true,
            ok: Confirmed { power: true, ..Confirmed::default() },
            #[cfg(not(feature = "watch-semantic-consumer"))]
            selfheal_unready: false };
        let r = run(b"desktop", 0xfbf1, 0x8000, obs);
        assert!(r.contains("state=UNREADY ") && r.contains("reason=PROBE_FAILED "));
        assert!(r.contains("screen=present gpu=pending appd=present launcher=present"));
        assert!(run(b"watch", 0xe7f1, 0x8000, obs).contains("target=watch-shell "));
        let bare = Observed { devmgr: false, ..obs };
        assert!(run(b"server-headless", 0x406d, 2, bare).contains("target=devmgr "));
    }

    #[test]
    fn touch_products_need_real_handshakes_before_optional_degradation() {
        let ok = Confirmed { fs: true, net: true, power: true, thermal: true, inputs: 1,
                             launcher: true, ..Confirmed::default() };
        let obs = Observed { screen: true, display: true, wm: true, input: true, launcher: true,
            appd: true, block: true, fs: true, shell: true, devmgr: true, net: true, ok,
            #[cfg(not(feature = "watch-semantic-consumer"))]
            selfheal_unready: false };
        for form in [b"phone".as_slice(), b"tablet"] {
            let mut body = b"P2".to_vec();
            body.extend(0x37bf9_u32.to_le_bytes());
            body.extend(0x180000_u32.to_le_bytes());
            body.extend(b"\x09qemu-virtberryos-qemu-");
            body.extend(form);
            let mut hash = berry_crypto::sha256::Sha256::new();
            hash.update(form);
            hash.update(b"\n");
            hash.update(&body);
            let contract = [hash.finalize().as_slice(), &body].concat();
            let diag = |o| {
                let mut line = [0; 256];
                let (_, n) = snapshot(form, &contract, o, &mut [0; 230], &mut line).unwrap();
                String::from_utf8(line[..n].to_vec()).unwrap()
            };
            assert!(diag(obs).contains("OPTIONAL_DEGRADED target=keyboard cap=input:keyboard policy=optional"));
            assert!(diag(Observed { ok: Confirmed { inputs: 3, ..ok }, ..obs }).contains("target=pointer"));
            assert!(diag(Observed { ok: Confirmed { inputs: 7, ..ok }, ..obs }).contains("state=READY "));
            for bad in [Observed { appd: false, ..obs }, Observed { wm: false, ..obs },
                        Observed { launcher: false, ..obs }, Observed { input: false, ..obs },
                        Observed { ok: Confirmed { launcher: false, watch: true, ..ok }, ..obs },
                        Observed { ok: Confirmed { inputs: 6, ..ok }, ..obs },
                        Observed { ok: Confirmed { inputs: 255, ..ok }, ..obs },
                        Observed { ok: Confirmed { net: false, ..ok }, ..obs }] {
                assert!(diag(bad).contains("state=UNREADY "));
            }
            assert_eq!(obs.verified(form) & (1 << 10), 0);
        }
    }

    #[test]
    fn p2_full_presence_and_each_required_probe_is_real() {
        let desktop = Observed {
            screen: true, display: true, wm: true, input: true, launcher: true,
            appd: true, block: true, fs: true, shell: true, devmgr: true, net: true,
            ok: Confirmed {
                fs: true, net: true, power: true, thermal: true, inputs: 7, launcher: true,
                ..Confirmed::default()
            },
            #[cfg(not(feature = "watch-semantic-consumer"))]
            selfheal_unready: false,
        };
        let ready = run_p2(b"desktop", 0x197bf1, 0x20000, desktop);
        assert!(ready.contains("state=READY "), "{ready}");

        // Every instrumented desktop-required bit has a distinct negative
        // leg. Bit 14 is the supervisor's own always-present probe; it has no
        // external ACK to remove and is intentionally covered by the positive
        // vector above.
        for bit in [0usize, 4, 5, 6, 7, 8, 9, 11, 12, 13, 16, 19, 20] {
            let mut bad = desktop;
            match bit {
                0 => bad.block = false,
                4 => bad.screen = false,
                5 => bad.fs = false,
                6 => bad.devmgr = false,
                7 => bad.display = false,
                8 => bad.input = false,
                9 => bad.wm = false,
                11 => bad.ok.launcher = false,
                12 => bad.appd = false,
                13 => bad.ok.power = false,
                16 => bad.ok.thermal = false,
                19 => bad.ok.inputs = 5, // touch + relative pointer, no keyboard
                20 => bad.ok.inputs = 3, // touch + keyboard, no relative pointer
                _ => unreachable!(),
            }
            let diag = run_p2(b"desktop", 0x197bf1, 0x20000, bad);
            assert!(diag.contains("state=UNREADY "), "bit {bit} was accepted: {diag}");
        }

        let watch = Observed {
            screen: true, display: true, wm: true, input: true,
            appd: false, launcher: false, block: true, fs: true, shell: true,
            devmgr: true, net: false,
            ok: Confirmed {
                fs: true, power: true, thermal: true, inputs: 1, watch: true,
                ..Confirmed::default()
            },
            #[cfg(not(feature = "watch-semantic-consumer"))]
            selfheal_unready: false,
        };
        let crown_optional = run_p2(b"watch", 0x367f1, 0x40000, watch);
        assert!(crown_optional.contains("state=DEGRADED ")
            && crown_optional.contains("target=crown"), "{crown_optional}");

        // The other shell's ACK is not a frame proof, even when all shared WM
        // and input observations are present.
        let mut watch_wrong = watch;
        watch_wrong.ok.watch = false;
        watch_wrong.launcher = true;
        watch_wrong.appd = true;
        watch_wrong.ok.launcher = true;
        let diag = run_p2(b"watch", 0x367f1, 0x40000, watch_wrong);
        assert!(diag.contains("state=UNREADY "), "wrong launcher ACK accepted: {diag}");
        const FRAME_BITS: u32 = (1 << 4) | (1 << 7) | (1 << 8) | (1 << 9);
        assert_eq!(watch_wrong.verified(b"watch") & FRAME_BITS, 0,
                   "launcher ACK must not verify Watch's shared frame bits");

        let mut desktop_wrong = desktop;
        desktop_wrong.ok.launcher = false;
        desktop_wrong.ok.watch = true;
        let diag = run_p2(b"desktop", 0x197bf1, 0x20000, desktop_wrong);
        assert!(diag.contains("state=UNREADY "), "wrong Watch ACK accepted: {diag}");
        assert_eq!(desktop_wrong.verified(b"desktop") & FRAME_BITS, 0,
                   "Watch ACK must not verify desktop's shared frame bits");

        let mut headless = desktop;
        headless.ok.launcher = true;
        let verified = headless.verified(b"server-headless");
        assert_eq!(verified & (1 << 12), 0,
                   "headless must not derive appd from a launcher ACK");
    }

    #[test]
    fn swipe_needs_explicit_desktop_and_screen() {
        for name in [b"desktop".as_slice(), b"watch", b"server-headless", b"phone", b"desktop\0x", b""] {
            let mut form = [0; berry_svcctl::FORM_CAP];
            form[..name.len()].copy_from_slice(name);
            assert_eq!(swipe_desktop(&form, true), name == b"desktop");
            assert!(!swipe_desktop(&form, false));
        }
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
