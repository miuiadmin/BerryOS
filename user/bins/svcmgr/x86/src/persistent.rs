//! 4.17 persistent desktop session: the explicit `X86_DESKTOP_SESSION=persistent`
//! image variant of the x86 desktop product.
//!
//! The composition is staged exactly like the bounded boot probe (signed
//! TREE_QUERY session as the launcher's stdin, dedicated input relay, shell
//! client), but once the launcher acknowledged and guifbd presented its client
//! frame, init prints `svcmgr: desktop READY keyboard=launcher` and holds the
//! cohort without a probe deadline.  The PS/2 and HID keyboard stays with
//! gui-inputd and the launcher for the whole hold; init only relays.  The stop
//! is explicit: the host writes `desktop-stop` on COM1, the kernel latches it
//! into a control page it lends init for the session (its handle rides the
//! once-only env; re-read here with the existing IPC_VMO_READ right), and init then
//! runs the 4.13 hot-stop path: ledger reverse undo (WM DETACH on the live wmd,
//! launcher → wmd → inputd → guifbd reaps), its own control ends, and the
//! residue/stale-name proof before it exits to bsh.
//!
//! Nothing here runs without the kernel env, which the kernel only forwards
//! behind the UserDebug fw_cfg gate and the variant's rootfs marker.  There is
//! no production control plane, authorization or power hook in this slice.

use super::*;

/// Guest-time bound on one hold iteration: init re-reads the kernel's stop
/// latch from the lent control page each time the wait set wakes or this elapses.
const HOLD_POLL_NS: u64 = 250_000_000;
/// Control-page word (kernel `SESSION_STOP_OFFSET`).
const STOP_OFFSET: u64 = 0;
const STOP_MAGIC: [u8; 8] = *b"DTOPSTOP";
const READY_LINE: &str = "svcmgr: desktop READY keyboard=launcher";

/// The kernel forwards this env only for the explicit persistent variant; its
/// value is the control page's VMO name.
pub(super) fn session_control() -> Option<Handle> {
    std::env::var("BERRY_X86_DESKTOP_PERSISTENT")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
}

/// The kernel's stop latch, read through the existing read right on the
/// control page lent to init.  No new syscall, wire op, tag or handle kind.
fn stop_requested(control: Handle) -> Result<bool, i32> {
    let mut word = [0u8; 8];
    let mut req = Request {
        op: IPC_VMO_READ,
        n: u64::from(control),
        buf: word.as_mut_ptr() as u64,
        aux: STOP_OFFSET,
        out: word.len() as u64,
        ..Request::default()
    };
    match x86_ipc(&mut req) {
        0 if word == STOP_MAGIC => Ok(true),
        0 if word == [0; 8] => Ok(false),
        0 => Err(-22),
        error => Err(error),
    }
}

/// One generation staged like the production probe: the launcher's stdin is
/// the signed TREE_QUERY server, so the live desktop keeps the production
/// input/semantic path (keys reach the focused search through the relay).
struct Session {
    generation: Generation,
    tree_client: Option<Service>,
    relay: InputRelay,
    control: Handle,
}

impl Session {
    fn start(info: Handle, control: Handle) -> Result<Self, i32> {
        let [handoff, stdin] = pair()?;
        let [console, pipe] = pair()?;
        let [present, present_srv] = pair()?;
        let [hdi, hdi_srv] = pair()?;
        let [input, input_srv] = pair()?;
        let [push, push_srv] = pair()?;
        let [ctl, wm_srv] = pair()?;
        let [launcher_input, launcher_input_srv] = pair()?;
        let [tree_client, tree_server] = pair()?;
        send(handoff, b"n", &[])?; // guifbd: GOP only, no virtio-mmio grant
        let mut g = Generation {
            tx: StartTxn::begin(1),
            services: [Service::default(); 4],
            shell: None,
            ends: [handoff, console, present, hdi, input, push, ctl],
            launcher_input: [launcher_input, launcher_input_srv],
            frame_lease: [0; 2],
        };
        println!("svcmgr: desktop session persistent gen=1");
        let mut failed: Option<i32> = None;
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
                            // Grants: the signed TREE_QUERY server as stdin,
                            // wm client, then the two borrowed frame names the
                            // kernel records at spawn, then the input end.
                            let result = Service::start(
                                child,
                                &[
                                    tree_server,
                                    client,
                                    g.frame_lease[0],
                                    g.frame_lease[1],
                                    launcher_input,
                                ],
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
                        failed = Some(-22);
                        break;
                    }
                    println!(
                        "svcmgr: spawn {} hp={}",
                        program(child),
                        g.services[child.idx()].process
                    );
                }
                Err(rc) => {
                    println!("svcmgr: spawn failed {} rc={rc}", program(child));
                    if g.tx.note_spawn_failed(child, GiftState::Fresh).is_err() {
                        failed = Some(-22);
                    } else {
                        failed = Some(rc);
                    }
                    break;
                }
            }
        }
        let mut exporter = None;
        if failed.is_none() && g.tx.complete() {
            // The signed exporter proves the production semantic path while
            // the session holds; its exit never ends the session.
            match tree_query_signature_vmo() {
                Ok(signature) => match Service::start_args(
                    None,
                    &[b"berryctl", b"tree-query", b"3", b"103"],
                    &[0, tree_client, signature],
                ) {
                    Ok(service) => {
                        println!("svcmgr: spawn berryctl tree-query hp={}", service.process);
                        exporter = Some(service);
                    }
                    Err(rc) => {
                        let _ = call(IPC_CLOSE, u64::from(signature));
                        println!("svcmgr: spawn berryctl failed rc={rc}");
                        failed = Some(rc);
                    }
                },
                Err(rc) => {
                    println!("svcmgr: tree-query signature failed rc={rc}");
                    failed = Some(rc);
                }
            }
        }
        if let Some(rc) = failed {
            if g.tx.complete() {
                let _ = g.tx.note_live_failed(Child::Launcher);
            }
            let _ = undo(&mut g.tx, &mut g.services, &mut g.shell, ctl);
            g.close_ends();
            for end in g.launcher_input {
                if end != 0 {
                    let _ = call(IPC_CLOSE, u64::from(end));
                }
            }
            let _ = berry_handle_close(tree_client);
            if let Some(service) = exporter.as_mut() {
                let _ = service.stop();
            }
            println!("svcmgr: desktop session start failed rc={rc}");
            return Err(rc);
        }
        Ok(Self {
            generation: g,
            tree_client: exporter,
            relay: InputRelay::new(),
            control,
        })
    }

    /// Hold until the explicit stop.  Until READY the probe cap still bounds
    /// the wait; afterwards only a child failure or the stop latch ends it.
    fn hold(&mut self) -> Result<(), i32> {
        let mut now = 0;
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            return Err(-6);
        }
        let ready_deadline = now + PROBE_CAP_NS;
        let mut ready = false;
        loop {
            let g = &mut self.generation;
            for service in &mut g.services {
                if let Err(err) = service.drain() {
                    println!("svcmgr: output wait failed rc={err}");
                    return Err(err);
                }
            }
            if let Some(service) = self.tree_client.as_mut() {
                if let Err(err) = service.drain() {
                    println!("svcmgr: tree-query output wait failed rc={err}");
                    return Err(err);
                }
            }
            if g.services[Child::Launcher.idx()].eof {
                self.relay.launcher_exit();
            }
            if let Err(err) = relay_input(g.launcher_input[1], g.ends[4], &mut self.relay) {
                println!("svcmgr: input relay failed rc={err}");
                return Err(err);
            }
            if g.services.iter().any(|s| s.eof) {
                return Err(-6);
            }
            // A finished exporter is reaped at once; its EOF is not a stop.
            if self.tree_client.as_ref().is_some_and(|s| s.eof) {
                Self::reap_exporter(&mut self.tree_client)?;
            }
            let live = g.services[Child::Launcher.idx()].launch_seen
                && g.services[Child::Guifbd.idx()].client_frame_seen;
            if live && !ready {
                println!("{READY_LINE}");
                ready = true;
            }
            if ready && stop_requested(self.control)? {
                return Ok(());
            }
            if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                return Err(-6);
            }
            let until = if ready {
                now + HOLD_POLL_NS
            } else {
                ready_deadline
            };
            if !ready && now >= until {
                return Err(-110);
            }
            let mut ends = [0u32; 7];
            let masks = [SIGNAL_READABLE as u64; 7];
            let mut n = 0;
            for service in g.services.iter().filter(|s| s.process != 0 && !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            if let Some(service) = self.tree_client.as_ref().filter(|s| !s.eof) {
                ends[n] = service.output as u32;
                n += 1;
            }
            ends[n] = g.launcher_input[1] as u32;
            n += 1;
            ends[n] = g.ends[4] as u32;
            n += 1;
            let (mut idx, mut observed) = (0usize, 0u64);
            match berry_object_wait_many(
                ends.as_ptr(),
                masks.as_ptr(),
                n,
                until,
                &mut idx,
                &mut observed,
            ) {
                0 | -11 => {}
                -110 => {}
                rc => return Err(rc),
            }
        }
    }

    /// The exporter is not one of the four GUI children. An immediate stop
    /// after READY must also close its process and output before claiming zero.
    fn reap_exporter(exporter: &mut Option<Service>) -> Result<(), i32> {
        if let Some(service) = exporter.as_mut() {
            let code = service.stop()?;
            println!("svcmgr: reap berryctl code={code}");
            *exporter = None;
        }
        Ok(())
    }

    /// Failure before the stop: the probe's own fallback face and rollback.
    fn failed(&mut self, rc: i32) -> Result<(), i32> {
        let closed = self.generation.services.iter().filter(|s| s.eof).count();
        println!("svcmgr: preload unready closed={closed}");
        if self.generation.services[Child::Launcher.idx()].eof {
            let console = self.generation.ends[1];
            let input = self.generation.ends[4];
            if let Err(rc) = fallback(console, input, &mut self.generation.services) {
                println!("svcmgr: fallback ended rc={rc}");
            }
        }
        if let Err(rc) = Self::reap_exporter(&mut self.tree_client) {
            println!("svcmgr: rollback failed berryctl rc={rc}");
        }
        self.relay.teardown();
        self.generation.teardown()?;
        Err(rc)
    }

    /// The explicit stop: the 4.13 hot-stop path with its residue receipts.
    fn stop(&mut self) -> Result<(), i32> {
        println!("svcmgr: desktop stop accepted");
        self.relay.teardown();
        let exporter = Self::reap_exporter(&mut self.tree_client);
        let (_, residue, stale) = self.generation.stop_generation()?;
        exporter?;
        if residue != 0 || stale != GEN_HANDLES {
            return Err(-9);
        }
        println!("svcmgr: desktop stop residue={residue} stale={stale}/{GEN_HANDLES}");
        println!("svcmgr: preload rolled back");
        Ok(())
    }
}

pub(super) fn supervise(info: Handle, control: Handle) -> Result<(), i32> {
    // Do not enter an unbounded hold with an unreadable or stale control page.
    if control == 0 || control == info || stop_requested(control)? {
        return Err(-22);
    }
    let mut session = Session::start(info, control)?;
    let held = session.hold();
    match held {
        Ok(()) => session.stop(),
        Err(rc) => session.failed(rc),
    }
}
