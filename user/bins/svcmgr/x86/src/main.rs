//! CPL3 init for the fixed-window x86 preview. Reuse the boot policy and
//! desktop transaction, not the ARM64 flat image or any GUI protocol stand-in.
//! An accepted spawn is not a handshake. EOF before a handshake (including
//! libc::park) fails the generation; P1 remains authoritative after rollback.

use berry_libc::io::{console_write, stdin_h};
use berry_sys::{
    berry_channel_recv, x86_ipc, X86IpcRequest as Request, IPC_CHANNEL_CREATE, IPC_CHANNEL_RECV,
    IPC_CLOSE, IPC_EXIT_CODE, IPC_SPAWN, IPC_TERMINATE, IPC_VMO_READ, IPC_WAIT_ONE,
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

#[derive(Default, Copy, Clone)]
struct Service {
    process: u64,
    output: u64,
    eof: bool,
}

impl Service {
    fn start(child: Child) -> Result<Self, i32> {
        let name = program(child).as_bytes();
        let mut argv = [0; 17];
        argv[..name.len()].copy_from_slice(name);
        let output = call(IPC_CHANNEL_CREATE, 0)?;
        let mut req = Request {
            op: IPC_SPAWN,
            buf: argv.as_ptr() as u64,
            n: (name.len() + 1) as u64,
            aux: output,
            ..Request::default()
        };
        let rc = x86_ipc(&mut req);
        if rc != 0 {
            // No process was published; the original channel is still ours.
            call(IPC_CLOSE, output)?;
            return Err(rc);
        }
        Ok(Self {
            process: req.out,
            output,
            eof: false,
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
                    Ok(_) => self.eof = true,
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
                    n @ 1..=256 => console_write(&bytes[..n as usize]),
                    err => return Err(err),
                }
            }
        }
        Ok(())
    }

    fn stop(&self) -> Result<i32, i32> {
        if call(IPC_WAIT_ONE, self.process) == Err(-11) {
            call(IPC_TERMINATE, self.process)?;
        }
        call(IPC_WAIT_ONE, self.process)?;
        let code = call(IPC_EXIT_CODE, self.process)? as i32;
        call(IPC_CLOSE, self.process)?;
        call(IPC_CLOSE, self.output)?;
        Ok(code)
    }
}

fn supervise() {
    let mut tx = StartTxn::begin(1);
    let mut services = [Service::default(); 4];
    for child in START_ORDER {
        match Service::start(child) {
            Ok(service) => {
                services[child.idx()] = service;
                if tx.note_started(child).is_err() {
                    return;
                }
                println!("svcmgr: spawn {} hp={}", program(child), service.process);
            }
            Err(rc) => {
                println!("svcmgr: spawn failed {} rc={rc}", program(child));
                if tx.note_spawn_failed(child, GiftState::Fresh).is_err() {
                    return;
                }
                break;
            }
        }
    }
    if tx.complete() {
        // Poll the cohort, not one synchronous spawn at a time. This bounded
        // boot probe is not steady-state supervision: no handshake is wired
        // yet, so even a live group must roll back rather than claim READY.
        'probe: for _ in 0..64 {
            for service in &mut services {
                if let Err(err) = service.poll() {
                    println!("svcmgr: output wait failed rc={err}");
                    break 'probe;
                }
            }
            if services.iter().all(|s| s.eof) {
                break;
            }
        }
        let closed = services.iter().filter(|s| s.eof).count();
        println!("svcmgr: preload unready closed={closed}");
        // The fourth stage includes the final live-group check, as on ARM64.
        if tx.note_live_failed(Child::Launcher).is_err() {
            return;
        }
    }
    while let Some(child) = tx.peek_undo() {
        match services[child.idx()].stop() {
            Ok(code) => println!("svcmgr: reap {} code={code}", program(child)),
            Err(rc) => {
                println!("svcmgr: rollback failed {} rc={rc}", program(child));
                return; // init exit revokes every remaining per-generation grant
            }
        }
        if tx.note_undone(child).is_err() {
            return;
        }
    }
    if tx.undo_finished() {
        println!("svcmgr: preload rolled back");
    }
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
        supervise();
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
