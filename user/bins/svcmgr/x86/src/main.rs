//! CPL3 init for the fixed-window x86 preview. Reuse the boot policy and
//! desktop transaction, not the ARM64 flat image or any GUI protocol stand-in.
//! An accepted spawn is not a handshake. EOF before a handshake (including
//! libc::park) fails the generation; P1 remains authoritative after rollback.

use berry_guiproto as gp;
use berry_libc::io::{console_write, stdin_h};
use berry_sys::{
    berry_channel_create, berry_channel_recv, berry_channel_send, berry_clock_read,
    berry_handle_close, berry_object_wait_many, berry_object_wait_one, x86_ipc, Handle, X86IpcRequest as Request,
    CLOCK_MONOTONIC, IPC_CHANNEL_CREATE, IPC_CHANNEL_RECV, IPC_CLOSE, IPC_EXIT_CODE, IPC_SPAWN,
    IPC_TERMINATE, IPC_VMO_CREATE, IPC_VMO_READ, IPC_VMO_WRITE, IPC_WAIT_ONE,
    SIGNAL_READABLE,
};
use svcmgr::{
    desktop_tx::{Child, GiftState, StartTxn, START_ORDER},
    gui_policy::gui_preload_allowed,
    product_ready::{desktop_required, snapshot, Observed},
};

#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn program(child: Child) -> &'static str {
    match child {
        Child::Guifbd => "guifbd",
        Child::Inputd => "gui-inputd",
        Child::Wmd => "gui-wmd",
        Child::Launcher => "berry-launcher",
    }
}

fn call(op: u32, n: u64) -> Result<u64, i32> {
    let mut req = Request {
        op,
        n,
        ..Request::default()
    };
    match x86_ipc(&mut req) {
        0 => Ok(req.out),
        err => Err(err),
    }
}

const TREE_QUERY_SIG_HEX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../../tools/fixtures/tree-query/sig.hex"
));
/// Boot probe wall bound: five signed round trips, each waiting for one
/// presented 1280x800 frame under TCG (far slower than the 60 Hz panel
/// period), plus teardown slack. The ARM64 arm keeps its own iteration budget.
const PROBE_CAP_NS: u64 = 12_000_000_000;
/// WM DETACH reply bound: gui-wmd may be mid-present with guifbd when the
/// launcher dies, and a 1280x800 software blit of the dead client's last
/// frame takes about a second under TCG before the server polls wm_srv again.
const DETACH_CAP_NS: u64 = 3_000_000_000;
/// Reap grace after a child's EOF: its exit syscall is one or two turns
/// behind the stdout close under the one-syscall-per-turn supervisor.
const EXIT_GRACE_NS: u64 = 200_000_000;

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let bytes = text.trim().as_bytes();
    if bytes.len() != N * 2 { return None; }
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    let mut out = [0; N];
    for (dst, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        *dst = digit(pair[0])?.checked_mul(16)?.checked_add(digit(pair[1])?)?;
    }
    Some(out)
}

/// Reuse the existing signed TREE_QUERY companion signature as a read-only
/// VMO gift.  The x86 request block is already in the product ABI; no syscall
/// or wire operation is introduced here.
fn tree_query_signature_vmo() -> Result<Handle, i32> {
    let sig = decode_hex::<64>(TREE_QUERY_SIG_HEX).ok_or(-22)?;
    let mut vmo_out = 0u32;
    let mut create = Request {
        op: IPC_VMO_CREATE,
        n: 4096,
        out: (&mut vmo_out as *mut Handle) as u64,
        ..Request::default()
    };
    let create_status = x86_ipc(&mut create);
    if create_status != 0 { return Err(create_status); }
    let vmo = vmo_out;
    let mut write = Request {
        op: IPC_VMO_WRITE,
        n: vmo as u64,
        buf: sig.as_ptr() as u64,
        aux: 0,
        out: sig.len() as u64,
        ..Request::default()
    };
    let write_status = x86_ipc(&mut write);
    if write_status != 0 {
        let _ = call(IPC_CLOSE, vmo as u64);
        return Err(write_status);
    }
    Ok(vmo)
}

#[derive(Default, Copy, Clone)]
struct Service {
    child: Option<Child>,
    process: u64,
    output: u64,
    eof: bool,
    launch_seen: bool,
    terminated: bool,
}

impl Service {
    fn start(child: Child, gifts: &[Handle]) -> Result<Self, i32> {
        Self::start_args(Some(child), &[program(child).as_bytes()], gifts)
    }

    fn start_args(child: Option<Child>, args: &[&[u8]], gifts: &[Handle]) -> Result<Self, i32> {
        let mut argv = [0; 256];
        let mut used = 0;
        for arg in args {
            if arg.is_empty() || used + arg.len() + 1 > argv.len() {
                return Err(-22);
            }
            argv[used..used + arg.len()].copy_from_slice(arg);
            used += arg.len();
            argv[used] = 0;
            used += 1;
        }
        let output = call(IPC_CHANNEL_CREATE, 0)?;
        let mut req = Request {
            op: IPC_SPAWN,
            buf: argv.as_ptr() as u64,
            n: used as u64,
            aux: output,
            // In: stdin followed by processargs extras. Out: process handle.
            flags: gifts.len() as u32,
            out: gifts.as_ptr() as u64,
            ..Request::default()
        };
        let rc = x86_ipc(&mut req);
        if rc != 0 {
            // No process was published; the original channel is still ours.
            call(IPC_CLOSE, output)?;
            return Err(rc);
        }
        Ok(Self {
            child,
            process: req.out,
            output,
            eof: false,
            launch_seen: false,
            terminated: false,
        })
    }

    fn poll(&mut self) -> Result<(), i32> {
        if self.eof {
            return Ok(());
        }
        match call(IPC_WAIT_ONE, self.output) {
            Err(-11) => {
                // Termination without an EOF is a failure too.
                match call(IPC_WAIT_ONE, self.process) {
                    Err(-11) => return Ok(()),
                    Ok(_) => {
                        self.eof = true;
                        if !self.terminated {
                            self.terminated = true;
                            if let Some(child) = self.child {
                                println!("svcmgr: TERMINATED {}", program(child));
                            }
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
            Ok(_) => {
                let mut bytes = [0u8; 256];
                let mut req = Request {
                    op: IPC_CHANNEL_RECV,
                    n: self.output,
                    buf: bytes.as_mut_ptr() as u64,
                    aux: bytes.len() as u64,
                    ..Request::default()
                };
                match x86_ipc(&mut req) {
                    0 => self.eof = true,
                    n @ 1..=256 => {
                        let n = n as usize;
                        if self.child == Some(Child::Launcher)
                            && bytes[..n].windows(b"LAUNCH ok".len()).any(|w| w == b"LAUNCH ok")
                        {
                            self.launch_seen = true;
                        }
                        console_write(&bytes[..n])
                    }
                    err => return Err(err),
                }
            }
        }
        Ok(())
    }

    /// Drain the one-slot output until it is empty. The EOF cannot queue
    /// behind a pending line, so only an empty slot lets `poll`'s exit check
    /// see a terminated child in the same iteration.
    fn drain(&mut self) -> Result<(), i32> {
        while call(IPC_WAIT_ONE, self.output).is_ok() && !self.eof {
            self.poll()?;
        }
        self.poll()
    }

    fn stop(&mut self) -> Result<i32, i32> {
        // libc closes stdout before PROCESS_EXIT, so a clean exit can show
        // its EOF one syscall ahead of the exit record. Park briefly on the
        // drained output end instead of terminating a child that is already
        // leaving; only a still-running process after the grace is killed.
        if self.eof && call(IPC_WAIT_ONE, self.process) == Err(-11) {
            let mut observed = 0;
            let mut now = 0;
            if berry_clock_read(CLOCK_MONOTONIC, &mut now) == 0 {
                let _ = berry_object_wait_one(
                    self.output as Handle,
                    SIGNAL_READABLE,
                    now + EXIT_GRACE_NS,
                    &mut observed,
                );
            }
        }
        if call(IPC_WAIT_ONE, self.process) == Err(-11) {
            call(IPC_TERMINATE, self.process)?;
        }
        call(IPC_WAIT_ONE, self.process)?;
        let code = call(IPC_EXIT_CODE, self.process)? as i32;
        call(IPC_CLOSE, self.process)?;
        call(IPC_CLOSE, self.output)?;
        // The output channel is gone: later wait sets must not name it.
        self.eof = true;
        Ok(code)
    }

    /// Trigger a real child death while retaining both handles for the normal
    /// poll/reap path.  Only init owns process authority; rollback remains the
    /// sole closer of the process/output handles.
    fn terminate(&self) -> Result<(), i32> {
        if self.process == 0 || call(IPC_WAIT_ONE, self.process).is_ok() {
            return Err(-16);
        }
        call(IPC_TERMINATE, self.process).map(|_| ())
    }
}

fn pair() -> Result<[Handle; 2], i32> {
    let (mut a, mut b) = (0, 0);
    match berry_channel_create(0, &mut a, &mut b) {
        0 => Ok([a, b]),
        err => Err(err),
    }
}

fn send(h: Handle, bytes: &[u8], hs: &[Handle]) -> Result<(), i32> {
    match berry_channel_send(h, bytes.as_ptr(), bytes.len(), hs.as_ptr(), hs.len()) {
        0 => Ok(()),
        err => Err(err),
    }
}

// As in the ARM64 launcher arm, only init owns the control endpoint. The
// acknowledgment must come back via the new private client, with an identity
// alias. Drain all stdout concurrently: a blocked writer cannot service RPCs.
fn shell_client(ctl: Handle, services: &mut [Service]) -> Result<(Handle, u32), i32> {
    let [cli, srv] = pair()?;
    let mut req = [0; gp::WM_ATTACH_ROLE_REQ_LEN];
    let n = gp::encode_wm_attach_role_req(&mut req, gp::WM_ROLE_SHELL).ok_or(-22)?;
    send(ctl, &req[..n], &[srv])?;
    for _ in 0..128 {
        for service in &mut *services {
            if service.process != 0 {
                service.poll()?;
            }
        }
        let mut rep = [0; gp::WM_ATTACH_ROLE_REP_LEN];
        let (mut nb, mut nh, mut alias) = (rep.len(), 1, 0);
        match berry_channel_recv(cli, rep.as_mut_ptr(), &mut nb, &mut alias, &mut nh) {
            -11 => continue,
            0 if nh == 1 && alias != 0 => {
                if berry_handle_close(alias) != 0 {
                    return Err(-9);
                }
                let Some(Ok(sid)) = gp::parse_wm_attach_role_rep(&rep[..nb]) else {
                    return Err(-22);
                };
                println!("svcmgr: WM shell attached sid={sid}");
                // The one-generation x86 table preserves IDs on transfer.
                // srv is now only an identifier: init has no authority on it.
                return Ok((cli, srv));
            }
            0 => return Err(-22),
            err => return Err(err),
        }
    }
    Err(-110)
}

/// Structural rule of the x86 supervisor: a child whose one-slot stdout is
/// pending is skipped until init drains it. Any path where init parks must
/// therefore also drain every live child, or a single diagnostic line from
/// any service freezes the whole WM chain behind the reply being awaited.
fn detach(ctl: Handle, server_id: u32, services: &mut [Service]) -> Result<(), i32> {
    let mut req = [0; gp::WM_DETACH_REQ_LEN];
    let n = gp::encode_wm_detach_req(&mut req, server_id);
    send(ctl, &req[..n], &[])?;
    let mut now = 0;
    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
        return Err(-6);
    }
    let deadline = now + DETACH_CAP_NS;
    while berry_clock_read(CLOCK_MONOTONIC, &mut now) == 0 && now < deadline {
        for service in services.iter_mut().filter(|s| !s.eof) {
            service.drain()?;
        }
        let mut rep = [0; 16];
        let (mut nb, mut nh) = (rep.len(), 0);
        match berry_channel_recv(
            ctl,
            rep.as_mut_ptr(),
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) {
            -11 => {
                // Park on the control end and on every live child's stdout;
                // a wake drains them all before the reply is checked again.
                let mut observed = 0;
                let mut idx = 0;
                let mut ends = [0u32; 6];
                let masks = [SIGNAL_READABLE as u64; 6];
                ends[0] = ctl as u32;
                let mut n = 1;
                for service in services.iter().filter(|s| !s.eof) {
                    ends[n] = service.output as u32;
                    n += 1;
                }
                match berry_object_wait_many(ends.as_ptr(), masks.as_ptr(), n, deadline, &mut idx, &mut observed) {
                    0 | -11 => continue,
                    -110 => break,
                    rc => return Err(rc),
                }
            }
            0 if nh == 0 && gp::parse_status_rep(&rep[..nb]) == Some(gp::ST_OK) => return Ok(()),
            0 => return Err(-22),
            err => return Err(err),
        }
    }
    Err(-110)
}

// This is feedback for the boot face, never a WM client frame callback.
fn boot_frame(console: Handle, display: &mut Service, seq: u32) -> Result<(), i32> {
    for _ in 0..64 {
        display.poll()?;
        let mut rep = [0; 16];
        let (mut nb, mut nh) = (rep.len(), 0);
        match berry_channel_recv(
            console,
            rep.as_mut_ptr(),
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) {
            -11 => continue,
            0 if nh == 0 => {
                let done = gp::parse_frame_done_rep(&rep[..nb]).ok_or(-22)?;
                if done.status != gp::FRAME_PRESENTED || done.present_seq != seq {
                    return Err(-22);
                }
                println!(
                    "svcmgr: boot frame presented seq={seq} ns={}",
                    done.presented_ns
                );
                return Ok(());
            }
            _ => return Err(-22),
        }
    }
    Err(-110)
}

const FRAME_LEASE_MAGIC: &[u8] = b"X86_FRAME_LEASE\0";

/// Receive the guifbd-owned pair over the existing supervisor hpipe.  The
/// handles are synthetic ServiceFb leases; svcmgr keeps the numeric lease
/// authority and only re-gifts the validated pair to berry-launcher.  guifbd
/// sends this binary handoff ahead of its first FrameDoneRep on the same
/// FIFO, so anything else on the channel here is a contract break.  Collected
/// after the other windows are staged (guifbd borrows their stack tails for
/// its two frames) and before init waits on gui-wmd (the slot is single, and
/// guifbd's blocked reply send must drain before its serve loop is needed).
fn recv_frame_lease(console: Handle, display: &mut Service) -> Result<[Handle; 2], i32> {
    for _ in 0..256 {
        display.poll()?;
        let mut msg = [0u8; 64];
        let (mut nb, mut nh) = (msg.len(), 0);
        match berry_channel_recv(
            console,
            msg.as_mut_ptr(),
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) {
            -11 => continue,
            0 if nh == 0 && nb == FRAME_LEASE_MAGIC.len() + 8
                && &msg[..FRAME_LEASE_MAGIC.len()] == FRAME_LEASE_MAGIC => {
                let a = u32::from_le_bytes(msg[FRAME_LEASE_MAGIC.len()..FRAME_LEASE_MAGIC.len() + 4].try_into().unwrap());
                let b = u32::from_le_bytes(msg[FRAME_LEASE_MAGIC.len() + 4..FRAME_LEASE_MAGIC.len() + 8].try_into().unwrap());
                if a == 0 || b == 0 || a == b { return Err(-22); }
                return Ok([a, b]);
            }
            0 => return Err(-22),
            _ => return Err(-22),
        }
    }
    Err(-110)
}

// On launcher failure, show the real fallback and let the user dismiss it.
// No controller -> no event; timeout still runs the same reverse rollback.
fn fallback(console: Handle, input: Handle, services: &mut [Service]) -> Result<(), i32> {
    let display = &mut services[Child::Guifbd.idx()];
    // seq=1 (splash) was consumed before the launcher spawn; this is seq=2.
    send(
        console,
        b"Launcher output closed. Press Enter to return to bsh.",
        &[],
    )?;
    boot_frame(console, display, 2)?;
    if services[Child::Inputd.idx()].eof {
        return Err(-6);
    }
    let mut req = [0; 4];
    let n = gp::encode_input_poll_req(&mut req, 1);
    send(input, &req[..n], &[])?;
    println!("svcmgr: awaiting INPUT_POLL");
    let (mut now, mut observed) = (0, 0);
    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
        return Err(-6);
    }
    let rc = berry_object_wait_one(input, SIGNAL_READABLE, now + 2_000_000_000, &mut observed);
    if rc != 0 {
        return Err(rc);
    }
    let mut rep = [0; gp::INPUT_REP_MAX];
    let (mut nb, mut nh) = (rep.len(), 0);
    if berry_channel_recv(
        input,
        rep.as_mut_ptr(),
        &mut nb,
        core::ptr::null_mut(),
        &mut nh,
    ) != 0
        || nh != 0
    {
        return Err(-22);
    }
    let events = gp::parse_input_events_rep(&rep[..nb])
        .and_then(Result::ok)
        .ok_or(-22)?;
    let ev = events.event(0).ok_or(-22)?;
    if events.count() != 1
        || ev.device_id != gp::DEV_KEYBOARD
        || ev.phase != gp::PHASE_DOWN
        || ev.x != u32::from(b'\n')
        || ev.timestamp_ns < now
    {
        return Err(-22);
    }
    println!(
        "svcmgr: INPUT_POLL DEV_KEYBOARD enter ns={}",
        ev.timestamp_ns
    );
    Ok(())
}

fn supervise(info: Handle) -> Result<(), i32> {
    // No fsmgr, appd or launcher frame VMAR on this port. The boot fallback
    // consumes the input endpoint instead of granting it to an unready shell.
    let [handoff, stdin] = pair()?;
    let [console, pipe] = pair()?;
    let [present, present_srv] = pair()?;
    let [hdi, hdi_srv] = pair()?;
    let [input, input_srv] = pair()?;
    let [push, push_srv] = pair()?;
    let [ctl, wm_srv] = pair()?;
    // Dedicated signed TREE_QUERY session: launcher receives the server as
    // its existing stdin gift, while berryctl later receives the client plus
    // the companion signature VMO. No GUI8 sentinel or new endpoint is used.
    let [tree_client, tree_server] = pair()?;
    send(handoff, b"n", &[])?; // guifbd: GOP only, no virtio-mmio grant
    let mut tx = StartTxn::begin(1);
    let mut services = [Service::default(); 4];
    let mut shell = None;
    let mut frame_lease = [0; 2];
    for child in START_ORDER {
        let start = match child {
            Child::Guifbd => Service::start(child, &[stdin, info, pipe, present_srv, hdi_srv]),
            Child::Inputd => Service::start(child, &[0, input_srv, push]),
            Child::Wmd => Service::start(child, &[0, wm_srv, push_srv, present, hdi]),
            Child::Launcher => {
                // The other windows are Running, so guifbd's two frames already
                // have their borrowed holes. Its lease handoff and first boot-
                // frame reply share the single-slot console channel: collect
                // both now, before gui-wmd needs guifbd's serve loop.
                let display = &mut services[Child::Guifbd.idx()];
                frame_lease = recv_frame_lease(console, display)?;
                boot_frame(console, display, 1)?;
                shell_client(ctl, &mut services).and_then(|(client, server_id)| {
                    shell = Some(server_id);
                    // Grants: stdin, wm client, then the two borrowed frame
                    // names. The kernel validates and records the lease; it is
                    // not a processargs extra on the child side.
                    let result = Service::start(child, &[tree_server, client, frame_lease[0], frame_lease[1]]);
                    if result.is_err() {
                        let _ = berry_handle_close(client);
                    }
                    result
                })
            }
        };
        match start {
            Ok(service) => {
                services[child.idx()] = service;
                if tx.note_started(child).is_err() {
                    return Err(-22);
                }
                println!("svcmgr: spawn {} hp={}", program(child), service.process);
            }
            Err(rc) => {
                println!("svcmgr: spawn failed {} rc={rc}", program(child));
                if tx.note_spawn_failed(child, GiftState::Fresh).is_err() {
                    return Err(-22);
                }
                break;
            }
        }
    }
    let mut tree_client_service = if tx.complete() {
        match tree_query_signature_vmo() {
            Ok(signature) => match Service::start_args(
                None,
                &[b"berryctl", b"tree-query", b"3", b"103"],
                &[0, tree_client, signature],
            ) {
                Ok(service) => {
                    println!("svcmgr: spawn berryctl tree-query hp={}", service.process);
                    Some(service)
                }
                Err(rc) => {
                    println!("svcmgr: spawn berryctl failed rc={rc}");
                    None
                }
            },
            Err(rc) => {
                println!("svcmgr: tree-query signature failed rc={rc}");
                None
            }
        }
    } else { None };
    if tx.complete() {
        // The kernel only forwards this environment when the existing x86
        // UserDebug fw_cfg gate and the non-production rootfs marker both pass.
        // Wait until the launcher has emitted its real LAUNCH acknowledgement,
        // then terminate that child through the existing syscall so the normal
        // TERMINATED → reverse reap → undo path is exercised.
        let crash_debug = std::env::var_os("BERRY_X86_CRASH_ROLLBACK").is_some();
        let mut crash_fired = false;
        // Poll the cohort, not one synchronous spawn at a time. This bounded
        // boot probe is not steady-state supervision. An accepted WM client
        // cannot stand in for the missing input device or a presented frame.
        // The bound is guest time, not poll count: the signed TREE_QUERY
        // exporter needs one presented frame per round trip, and a 1280x800
        // software frame takes far longer than the 60 Hz panel period. Between
        // polls init parks on every output end at once; a busy poll would spend
        // the supervisor's whole per-boot turn budget while the launcher renders.
        let mut probe_now = 0;
        if berry_clock_read(CLOCK_MONOTONIC, &mut probe_now) != 0 {
            return Err(-6);
        }
        let probe_deadline = probe_now + PROBE_CAP_NS;
        'probe: loop {
            for service in &mut services {
                if let Err(err) = service.drain() {
                    println!("svcmgr: output wait failed rc={err}");
                    break 'probe;
                }
            }
            if let Some(service) = tree_client_service.as_mut() {
                if let Err(err) = service.drain() {
                    println!("svcmgr: tree-query output wait failed rc={err}");
                    break 'probe;
                }
            }
            if services[Child::Launcher.idx()].eof
                || tree_client_service.as_ref().is_some_and(|service| service.eof)
            {
                break;
            }
            if crash_debug && !crash_fired && services[Child::Launcher.idx()].launch_seen {
                println!("svcmgr: crash trigger armed child=berry-launcher");
                if let Err(rc) = services[Child::Launcher.idx()].terminate() {
                    println!("svcmgr: crash trigger failed rc={rc}");
                } else {
                    crash_fired = true;
                }
            }
            // Park until any output end is readable or the cap expires; the
            // deadline is absolute so a slow frame cannot extend the probe.
            let mut ends = [0u32; 5];
            let masks = [SIGNAL_READABLE as u64; 5];
            let mut n = 0;
            for service in services.iter().filter(|s| s.process != 0 && !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            if let Some(service) = tree_client_service.as_ref().filter(|s| !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            if n == 0 {
                break;
            }
            let (mut idx, mut observed) = (0usize, 0u64);
            match berry_object_wait_many(ends.as_ptr(), masks.as_ptr(), n, probe_deadline, &mut idx, &mut observed) {
                0 | -11 => continue,
                -110 => break,
                rc => {
                    println!("svcmgr: boot probe wait failed rc={rc}");
                    break 'probe;
                }
            }
        }
        let closed = services.iter().filter(|s| s.eof).count();
        println!("svcmgr: preload unready closed={closed}");
        if services[Child::Launcher.idx()].eof {
            if let Err(rc) = fallback(console, input, &mut services) {
                println!("svcmgr: fallback ended rc={rc}");
            }
        }
        // The fourth stage includes the final live-group check, as on ARM64.
        if tx.note_live_failed(Child::Launcher).is_err() {
            return Err(-22);
        }
    }
    if let Some(service) = tree_client_service.as_mut() {
        match service.stop() {
            Ok(code) => println!("svcmgr: reap berryctl code={code}"),
            Err(rc) => println!("svcmgr: rollback failed berryctl rc={rc}"),
        }
    }
    while let Some(child) = tx.peek_undo() {
        if child == Child::Wmd {
            if let Some(server_id) = shell.take() {
                match detach(ctl, server_id, &mut services) {
                    Ok(()) => println!("svcmgr: WM shell detached"),
                    Err(rc) => println!("svcmgr: WM detach failed rc={rc}"),
                }
            }
        }
        match services[child.idx()].stop() {
            Ok(code) => println!("svcmgr: reap {} code={code}", program(child)),
            Err(rc) => {
                println!("svcmgr: rollback failed {} rc={rc}", program(child));
                return Err(rc); // init exit revokes every remaining per-generation grant
            }
        }
        if tx.note_undone(child).is_err() {
            return Err(-22);
        }
    }
    if tx.undo_finished() {
        println!("svcmgr: preload rolled back");
    }
    Ok(())
}

fn screen(info: u32) -> bool {
    // The established fbinfo prefix uses byte stride. This VMO grants geometry,
    // not an arbitrary writable device alias or a permission to display pixels.
    let mut words = [0u64; 5];
    let mut req = Request {
        op: IPC_VMO_READ,
        n: u64::from(info),
        buf: words.as_mut_ptr() as u64,
        out: core::mem::size_of_val(&words) as u64,
        ..Request::default()
    };
    if info == 0 || x86_ipc(&mut req) != 0 {
        return false;
    }
    let [_, w, h, stride, fmt] = words;
    if w == 0 || h == 0 || stride / 4 < w || fmt > 1 {
        return false;
    }
    println!("svcmgr: GOP fbinfo {w}x{h} stride={stride} fmt={fmt}");
    true
}

fn main() {
    let form = std::env::args().nth(1).unwrap_or_default();
    let mut bytes = [0u8; 128];
    let mut nb = bytes.len();
    let mut info = 0;
    let mut nh = 1;
    if berry_channel_recv(stdin_h(), bytes.as_mut_ptr(), &mut nb, &mut info, &mut nh) != 0 {
        nb = 0;
        nh = 0;
    }
    let contract = &bytes[..nb];
    let screen = nh == 1 && screen(info);
    if desktop_required(form.as_bytes(), contract) && gui_preload_allowed(u8::from(screen)) {
        if let Err(rc) = supervise(info) {
            println!("svcmgr: preload failed rc={rc}");
        }
    }
    let (mut env, mut line) = ([0; 230], [0; 256]);
    let observed = Observed {
        screen,
        ..Observed::default()
    };
    if let Some((_, len)) = snapshot(form.as_bytes(), contract, observed, &mut env, &mut line) {
        console_write(&line[..len]);
    }
}
