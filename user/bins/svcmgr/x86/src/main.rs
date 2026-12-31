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

mod input_relay;
use input_relay::{InputRelay, Owner, RelayError, ReplyAction};
#[cfg(feature = "x86-desktop-session")]
mod persistent;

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

fn relay_error(err: RelayError) -> i32 {
    match err {
        RelayError::Closed => -9,
        RelayError::Pending => -16,
        RelayError::LauncherGone => -6,
        RelayError::NoPending => -11,
    }
}

fn recv_input_slot(src: Handle, bytes: &mut [u8]) -> Result<Option<usize>, i32> {
    let (mut nb, mut nh) = (bytes.len(), 0usize);
    let rc = berry_channel_recv(src, bytes.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
    if rc == -11 {
        return Ok(None);
    }
    if rc < 0 || nh != 0 {
        return Err(if rc < 0 { rc } else { -22 });
    }
    let len = if rc > 0 { rc as usize } else { nb };
    if len == 0 || len > bytes.len() {
        return Err(-22);
    }
    Ok(Some(len))
}

/// Relay one side of the dedicated launcher pair through inputd.  The state
/// machine is the authority for the single pending owner; the channel ends are
/// deliberately never aliased or concurrently drained.
fn relay_input(launcher_input_srv: Handle, input: Handle, relay: &mut InputRelay) -> Result<(), i32> {
    let mut bytes = [0u8; gp::INPUT_REP_MAX];
    if !relay.waiting() {
        let Some(len) = recv_input_slot(launcher_input_srv, &mut bytes)? else {
            return Ok(());
        };
        if gp::parse_input_poll_req(&bytes[..len]).is_none() {
            return Err(-22);
        }
        if berry_channel_send(input, bytes.as_ptr(), len, core::ptr::null(), 0) != 0 {
            return Err(-16);
        }
        relay.begin(Owner::Launcher).map_err(relay_error)?;
        return Ok(());
    }
    let Some(len) = recv_input_slot(input, &mut bytes)? else {
        return Ok(());
    };
    match relay.reply().map_err(relay_error)? {
        ReplyAction::Deliver(Owner::Launcher) => {
            if berry_channel_send(launcher_input_srv, bytes.as_ptr(), len, core::ptr::null(), 0) != 0 {
                return Err(-16);
            }
        }
        // Fallback requests are handled synchronously by `fallback`; seeing
        // one here would mean a routing invariant was broken.
        ReplyAction::Deliver(Owner::Fallback) => return Err(-22),
        ReplyAction::DropOrphanedLauncher => {}
    }
    Ok(())
}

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
    // The init IPC handler writes a full u64 through req.out, not a Handle.
    let mut vmo_out = 0u64;
    let mut create = Request {
        op: IPC_VMO_CREATE,
        n: 4096,
        out: (&mut vmo_out as *mut u64) as u64,
        ..Request::default()
    };
    let create_status = x86_ipc(&mut create);
    if create_status != 0 { return Err(create_status); }
    let vmo = Handle::try_from(vmo_out).map_err(|_| -9)?;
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
    /// guifbd's verbose client-frame trace reached init (4.13 live receipt).
    client_frame_seen: bool,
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
            client_frame_seen: false,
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
                        let line = &bytes[..n];
                        if self.child == Some(Child::Launcher)
                            && line.windows(b"LAUNCH ok".len()).any(|w| w == b"LAUNCH ok")
                        {
                            self.launch_seen = true;
                        }
                        // guifbd's first system-face blit for the launcher
                        // client (sid=ffff) is the presented client frame.
                        if self.child == Some(Child::Guifbd)
                            && line.windows(b"guifbd: F sid=ffff ".len()).any(|w| w == b"guifbd: F sid=ffff ")
                        {
                            self.client_frame_seen = true;
                        }
                        console_write(line)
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
    let mut relay = InputRelay::new();
    relay.launcher_exit();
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
    relay.begin(Owner::Fallback).map_err(relay_error)?;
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
    if relay.reply().map_err(relay_error)? != ReplyAction::Deliver(Owner::Fallback) {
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
    relay.teardown();
    println!(
        "svcmgr: INPUT_POLL DEV_KEYBOARD enter ns={}",
        ev.timestamp_ns
    );
    Ok(())
}

/// Reverse undo shared by the bounded boot probe and the hotplug fixture:
/// launcher first (DETACH while wmd lives), then wmd, inputd, guifbd.
fn undo(tx: &mut StartTxn, services: &mut [Service], shell: &mut Option<u32>, ctl: Handle) -> Result<(), i32> {
    while let Some(child) = tx.peek_undo() {
        if child == Child::Wmd {
            if let Some(server_id) = shell.take() {
                match detach(ctl, server_id, services) {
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
    Ok(())
}

/// Non-production 4.13 fixture switch. The kernel forwards this env only when
/// the existing UserDebug fw_cfg gate and the rootfs marker
/// `etc/x86-desktop-hotplug-debug` both match; ordinary disks never see it.
fn hotplug_debug() -> bool {
    std::env::var_os("BERRY_X86_DESKTOP_HOTPLUG").is_some()
}

/// Guest-time hold once a generation is live: a host screendump must land on
/// the launcher frame before the hot stop begins.
const HOLD_NS: u64 = 3_000_000_000;
/// Channel and endpoint names one generation owns: 4 output channels + 7 control ends.
const GEN_ENDS: usize = 13;
/// Every handle name one generation owns: 4 process + GEN_ENDS channel/endpoint names.
const GEN_HANDLES: usize = 4 + GEN_ENDS;

/// Names one generation owns. Process handles are generation-tagged by the
/// kernel (a stale one never names the new task); channel and endpoint names
/// are retired at the stop and their slots may serve the next generation only
/// after every one of them is proven dead.
struct GenNames {
    process: [u64; 4],
    ends: [u64; GEN_ENDS],
}

/// One generation of the desktop composition under the same init. The
/// windows are restaged by the kernel for generation 2; init keeps no state
/// of the previous generation except the handle names it proves dead.
struct Generation {
    tx: StartTxn,
    services: [Service; 4],
    /// WM server id of the shell client (DETACH target) once attached.
    shell: Option<u32>,
    /// init's own control ends: handoff, console, present, hdi, input, push, ctl.
    ends: [Handle; 7],
    /// Dedicated launcher input pair: launcher owns the first end, init keeps
    /// the server end and relays to the existing inputd `input` end.
    launcher_input: [Handle; 2],
    /// The two ServiceFb lease names handed to the launcher (authority record).
    frame_lease: [Handle; 2],
}

impl Generation {
    fn start(info: Handle, gen: u32) -> Result<Self, i32> {
        let [handoff, stdin] = pair()?;
        let [console, pipe] = pair()?;
        let [present, present_srv] = pair()?;
        let [hdi, hdi_srv] = pair()?;
        let [input, input_srv] = pair()?;
        let [push, push_srv] = pair()?;
        let [ctl, wm_srv] = pair()?;
        let [launcher_input, launcher_input_srv] = pair()?;
        send(handoff, b"n", &[])?; // guifbd: GOP only, no virtio-mmio grant
        let mut g = Self {
            tx: StartTxn::begin(gen),
            services: [Service::default(); 4],
            shell: None,
            ends: [handoff, console, present, hdi, input, push, ctl],
            launcher_input: [launcher_input, launcher_input_srv],
            frame_lease: [0; 2],
        };
        println!("svcmgr: hotplug gen={gen} begin");
        let mut failed: Option<(Child, i32)> = None;
        for child in START_ORDER {
            let started = match child {
                Child::Guifbd => Service::start(child, &[stdin, info, pipe, present_srv, hdi_srv]),
                Child::Inputd => Service::start(child, &[0, input_srv, push]),
                Child::Wmd => Service::start(child, &[0, wm_srv, push_srv, present, hdi]),
                Child::Launcher => {
                    // Same staging as the bounded probe: the lease handoff and
                    // the first boot frame share guifbd's console channel, and
                    // the shell client attaches before the launcher spawn.
                    let staged = recv_frame_lease(console, &mut g.services[Child::Guifbd.idx()])
                        .and_then(|lease| {
                            g.frame_lease = lease;
                            boot_frame(console, &mut g.services[Child::Guifbd.idx()], 1)
                        })
                        .and_then(|()| shell_client(ctl, &mut g.services));
                    match staged {
                        Err(rc) => Err(rc),
                        Ok((client, server_id)) => {
                            g.shell = Some(server_id);
                            // Grants: stdin (none: no TREE_QUERY session in this
                            // fixture), wm client, then the two borrowed frame
                            // names the kernel records at spawn.
                            let result = Service::start(
                                child,
                                &[0, client, g.frame_lease[0], g.frame_lease[1], launcher_input],
                            );
                            if result.is_err() {
                                let _ = berry_handle_close(client);
                            }
                            result
                        }
                    }
                }
            };
            match started {
                Ok(service) => {
                    g.services[child.idx()] = service;
                    if g.tx.note_started(child).is_err() {
                        failed = Some((child, -22));
                        break;
                    }
                    println!("svcmgr: spawn {} hp={}", program(child), g.services[child.idx()].process);
                }
                Err(rc) => {
                    println!("svcmgr: spawn failed {} rc={rc}", program(child));
                    if g.tx.note_spawn_failed(child, GiftState::Fresh).is_err() {
                        failed = Some((child, -22));
                    } else {
                        failed = Some((child, rc));
                    }
                    break;
                }
            }
        }
        match failed {
            None => Ok(g),
            Some((_, rc)) => {
                let _ = undo(&mut g.tx, &mut g.services, &mut g.shell, ctl);
                g.close_ends();
                for end in g.launcher_input {
                    if end != 0 {
                        let _ = call(IPC_CLOSE, u64::from(end));
                    }
                }
                println!("svcmgr: hotplug gen={gen} start failed rc={rc}");
                Err(rc)
            }
        }
    }

    /// Bounded probe until the launcher acknowledged and guifbd presented its
    /// first client frame, then a short hold. Any child EOF before that is a
    /// failure of the generation.
    fn wait_live(&mut self) -> Result<(), i32> {
        let mut now = 0;
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            return Err(-6);
        }
        let deadline = now + PROBE_CAP_NS;
        let mut hold_until = None;
        let mut input_relay = InputRelay::new();
        loop {
            for service in &mut self.services {
                service.drain()?;
            }
            if self.services[Child::Launcher.idx()].eof {
                input_relay.launcher_exit();
            }
            relay_input(self.launcher_input[1], self.ends[4], &mut input_relay)?;
            if self.services.iter().any(|s| s.eof) {
                return Err(-6);
            }
            let live = self.services[Child::Launcher.idx()].launch_seen
                && self.services[Child::Guifbd.idx()].client_frame_seen;
            if live && hold_until.is_none() {
                println!(
                    "svcmgr: hotplug gen={} live mask=0x{:02x}",
                    self.tx.generation(),
                    self.tx.live_mask()
                );
                hold_until = Some(now + HOLD_NS);
            }
            let until = hold_until.unwrap_or(deadline);
            if now >= until {
                return if live { Ok(()) } else { Err(-110) };
            }
            let mut ends = [0u32; 6];
            let masks = [SIGNAL_READABLE as u64; 6];
            for (slot, service) in ends[..4].iter_mut().zip(self.services.iter()) {
                *slot = service.output as u32;
            }
            ends[4] = self.launcher_input[1] as u32;
            ends[5] = self.ends[4] as u32;
            let (mut idx, mut observed) = (0usize, 0u64);
            match berry_object_wait_many(ends.as_ptr(), masks.as_ptr(), 6, until, &mut idx, &mut observed) {
                0 | -11 => {}
                -110 => {}
                rc => return Err(rc),
            }
            if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                return Err(-6);
            }
        }
    }

    /// Every handle name this generation owns, for the stale probe.
    fn names(&self) -> GenNames {
        let mut names = GenNames { process: [0; 4], ends: [0; GEN_ENDS] };
        for (slot, service) in names.process.iter_mut().zip(&self.services) {
            *slot = service.process;
        }
        for (slot, service) in names.ends[..4].iter_mut().zip(&self.services) {
            *slot = service.output;
        }
        for (slot, end) in names.ends[4..].iter_mut().zip(self.ends) {
            *slot = u64::from(end);
        }
        names.ends[11] = u64::from(self.launcher_input[0]);
        names.ends[12] = u64::from(self.launcher_input[1]);
        names
    }

    /// Hot stop with receipts: the ledger's reverse undo (WM DETACH on the
    /// live wmd, four reaps), then init's own control ends. Zero residue in
    /// init's tables is asserted before the kernel is asked to reject every
    /// name of the generation.
    fn stop_generation(&mut self) -> Result<(GenNames, usize, usize), i32> {
        let names = self.names();
        if self.tx.note_live_failed(Child::Launcher).is_err() {
            return Err(-22);
        }
        let ctl = self.ends[6];
        undo(&mut self.tx, &mut self.services, &mut self.shell, ctl)?;
        self.close_ends();
        for end in self.launcher_input {
            if end != 0 {
                let _ = call(IPC_CLOSE, u64::from(end));
            }
        }
        self.launcher_input = [0; 2];
        for service in &mut self.services {
            service.process = 0;
            service.output = 0;
        }
        self.frame_lease = [0; 2];
        let residue = self.residue();
        let stale = dead(&names.process, false) + dead(&names.ends, true);
        Ok((names, residue, stale))
    }

    fn hot_stop(&mut self) -> Result<GenNames, i32> {
        let (names, residue, stale) = self.stop_generation()?;
        println!(
            "svcmgr: hotplug gen={} stop residue={residue} stale={stale}/{GEN_HANDLES}",
            self.tx.generation()
        );
        if residue != 0 || stale != GEN_HANDLES {
            return Err(-9);
        }
        Ok(names)
    }

    /// Final rollback of the last generation: the bounded probe's own path.
    fn teardown(&mut self) -> Result<(), i32> {
        if self.tx.failed().is_none() && self.tx.note_live_failed(Child::Launcher).is_err() {
            return Err(-22);
        }
        let ctl = self.ends[6];
        undo(&mut self.tx, &mut self.services, &mut self.shell, ctl)?;
        self.close_ends();
        for end in self.launcher_input {
            if end != 0 {
                let _ = call(IPC_CLOSE, u64::from(end));
            }
        }
        self.launcher_input = [0; 2];
        if self.tx.undo_finished() {
            println!("svcmgr: preload rolled back");
        }
        Ok(())
    }

    fn close_ends(&mut self) {
        for end in self.ends {
            if end != 0 {
                let _ = call(IPC_CLOSE, u64::from(end));
            }
        }
        self.ends = [0; 7];
    }

    /// Live names still recorded in init's own tables.
    fn residue(&self) -> usize {
        self.services.iter().filter(|s| s.process != 0 || s.output != 0).count()
            + self.ends.iter().filter(|&&e| e != 0).count()
            + self.launcher_input.iter().filter(|&&e| e != 0).count()
            + usize::from(self.frame_lease != [0; 2])
            + usize::from(self.shell.is_some())
    }
}

/// Dead-name proof. A process name goes through init's request block, which
/// checks the restage generation and the reap state; a channel or Links end
/// goes through the real wait stub, which answers -EBADF only for a name
/// that is nobody's now (a live end answers with its signals or -EAGAIN).
fn dead(names: &[u64], wait_stub: bool) -> usize {
    let mut observed = 0u64;
    names.iter().filter(|&&h| if wait_stub {
        h != 0 && berry_object_wait_one(h as Handle, SIGNAL_READABLE, 0, &mut observed) == -9
    } else {
        h != 0 && call(IPC_WAIT_ONE, h) == Err(-9)
    }).count()
}

/// Non-production 4.13 fixture: hot stop and hot start of the desktop
/// composition under one init. Generation 1 starts through the ordinary
/// staging, reaches its first client frame and is hot-stopped with receipts;
/// generation 2 restages the same four windows through a fresh StartTxn while
/// every process name of generation 1 must stay dead, then leaves through the
/// bounded probe's own rollback. Nothing here runs without the kernel env.
fn supervise_hotplug(info: Handle) -> Result<(), i32> {
    let mut generation = Generation::start(info, 1)?;
    let mut first = GenNames { process: [0; 4], ends: [0; GEN_ENDS] };
    let stopped = generation.wait_live().and_then(|()| {
        first = generation.names();
        generation.hot_stop()
    });
    if let Err(rc) = stopped {
        let _ = generation.teardown();
        return Err(rc);
    }
    let mut generation = Generation::start(info, 2)?;
    let live = generation.wait_live().and_then(|()| {
        // Generation 2 is live: every process name of generation 1 still
        // names nothing. The eleven channel/endpoint names were proven dead
        // at the stop; their slots now belong to generation 2.
        let stale = dead(&first.process, false);
        println!("svcmgr: hotplug gen=1 process-names-dead rejected={stale}/4");
        if stale == 4 { Ok(()) } else { Err(-9) }
    });
    let torn = generation.teardown();
    live.and(torn)
}

fn supervise(info: Handle) -> Result<(), i32> {
    if hotplug_debug() {
        return supervise_hotplug(info);
    }
    #[cfg(feature = "x86-desktop-session")]
    if let Some(control) = persistent::session_control() {
        return persistent::supervise(info, control);
    }
    // No fsmgr, appd or launcher frame VMAR on this port. The boot fallback
    // consumes the input endpoint instead of granting it to an unready shell.
    let [handoff, stdin] = pair()?;
    let [console, pipe] = pair()?;
    let [present, present_srv] = pair()?;
    let [hdi, hdi_srv] = pair()?;
    let [input, input_srv] = pair()?;
    let [push, push_srv] = pair()?;
    let [ctl, wm_srv] = pair()?;
    let [launcher_input, launcher_input_srv] = pair()?;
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
                    let result = Service::start(
                        child,
                        &[tree_server, client, frame_lease[0], frame_lease[1], launcher_input],
                    );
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
    let mut input_relay = InputRelay::new();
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
            if services[Child::Launcher.idx()].eof {
                input_relay.launcher_exit();
            }
            if let Err(err) = relay_input(launcher_input_srv, input, &mut input_relay) {
                println!("svcmgr: input relay failed rc={err}");
                break 'probe;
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
            let mut ends = [0u32; 7];
            let masks = [SIGNAL_READABLE as u64; 7];
            let mut n = 0;
            for service in services.iter().filter(|s| s.process != 0 && !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            if let Some(service) = tree_client_service.as_ref().filter(|s| !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            ends[n] = launcher_input_srv as u32;
            n += 1;
            ends[n] = input as u32;
            n += 1;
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
    undo(&mut tx, &mut services, &mut shell, ctl)?;
    input_relay.teardown();
    for end in [launcher_input, launcher_input_srv] {
        let _ = berry_handle_close(end);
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
