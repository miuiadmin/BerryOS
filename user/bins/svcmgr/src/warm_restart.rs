//! Test-image-only static service slot, independent of the window-manager domain.
//! The supervisor owns the VMO, channel, image choice, and generation. Neither
//! client-supplied handles nor executable bytes are accepted by this endpoint.
use super::*;
use berry_lifecycle as lc;
use svcctl::{ColdReset, RestartEvent, RestartPlan, RestartReceipt, RestartState, RestartVerdict};
use svcmgr::warm_slot::{
    admitted, edit_pair, observed_edit, saved_counter, Image, Restored, EDITS, IMAGE, SLOT,
    SNAPSHOT,
};

const POLICY: svcctl::RestartPolicy = svcctl::RestartPolicy {
    max_attempts: 8,
    timeout_ticks: 1, // one absolute deadline per phase
    required_degraded_mask: 0,
};

// SAFETY: only the main supervisor thread in arm/serve/reap owns this slot.
static mut ACTIVE: Option<Supervisor> = None;

struct Owned(Handle);

impl Owned {
    fn pair() -> Option<(Self, Self)> {
        channel_pair_try().map(|(a, b)| (Self(a), Self(b)))
    }

    fn narrow(&self, rights: berry_sys::Rights) -> Option<Self> {
        let mut h = 0;
        (berry_handle_duplicate(self.0, rights | RIGHT_TRANSFER, &mut h) == 0 && h != 0)
            .then(|| Self(h))
    }

    fn take(self) -> Handle {
        let h = self.0;
        core::mem::forget(self);
        h
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = berry_handle_close(self.0);
    }
}

struct Supervisor {
    image: Image,
    edits: Option<[Image; 2]>,
    service: Option<Instance>,
    state: RestartState,
    generation: u32,
    attempt: u8,
    elapsed: u32,
}

struct Instance {
    child: ChildHandles,
    lifecycle: Owned,
    state: Owned,
    output: Owned,
}

/// Fixed, explicitly opted-in, debuggable slot in the immutable test archive.
/// No filename, capability, or debug bit comes from a restart request or BWRM.
#[inline(never)]
fn admitted_image((pos, len): (u64, u64)) -> Option<(u64, u64)> {
    let mut name = [0; SLOT.len()];
    if cpio_find(H_ROOTFS, b"etc/svcctl-reload").is_some()
        || len != name.len() as u64
        || berry_vmo_read(H_ROOTFS, name.as_mut_ptr(), pos, name.len()) != 0
        || !admitted(prod_form(), &name)
    {
        return None;
    }
    checked_image(cpio_find(H_ROOTFS, IMAGE)?)
}

#[inline(never)]
fn checked_image((off, size): Image) -> Option<Image> {
    let mut head = [0; 4096];
    let n = head.len().min(size as usize);
    if berry_vmo_read(H_ROOTFS, head.as_mut_ptr(), off, n) != 0 {
        return None;
    }
    berry_loader::elf_head_strict(&head[..n], size).ok()?;
    Some((off, size))
}

/// Private stdout and lifecycle pair on every spawn. The client has only its
/// control endpoint. A service reads its state at start and writes on the next
/// pause, hence RW without MAP/DUPLICATE. No rootfs, fs, net or desktop gift.
#[inline(never)]
fn launch(
    image: (u64, u64),
    args: &[&[u8]],
    state: Option<&Owned>,
) -> Option<(ChildHandles, Owned, Owned)> {
    let (out, writer) = Owned::pair()?;
    let (server, peer) = Owned::pair()?;
    let client = peer.narrow(RIGHT_SEND | RIGHT_RECV)?;
    let vmo = match state {
        Some(v) => Some(v.narrow(RIGHT_READ | RIGHT_WRITE)?),
        None => None,
    };
    let gifts = [client.0, vmo.as_ref().map_or(0, |v| v.0)];
    let child = spawn_rootfs_elf_with(
        H_ROOTFS,
        &SpawnSpec {
            name: IMAGE,
            data_off: image.0,
            data_len: image.1,
            stdout: writer.0,
            stack_pages: 16,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args,
            extra_gifts: &gifts[..1 + usize::from(vmo.is_some())],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: true,
            env: &[],
            boot_role: false,
        },
        SpawnOpts {
            window_read_only: false,
            syscall_mask: Some(app_syscall_mask(FsGrant::Absent)),
        },
    );
    if child.is_ok() || spawn_nomem_take() == Some(SpawnNomem::Migrated) {
        client.take();
        if let Some(gift) = vmo {
            gift.take();
        }
    }
    Some((child.ok()?, server, out))
}

impl Instance {
    #[inline(never)]
    fn spawn(
        image: (u64, u64),
        generation: u32,
        snapshot: Option<&[u8; SNAPSHOT]>,
    ) -> Option<Self> {
        let mut h = 0;
        let size = lc::STATE_VMO_SZ as u64;
        if berry_vmo_create(size, 0, &mut h) != 0 || h == 0 {
            return None;
        }
        let state = Owned(h);
        if berry_vmo_commit(h, 0, size) != 0 {
            return None;
        }
        // Copy only the bytes verified before the old process was stopped. A
        // retained alias or a late write cannot change this new VMO.
        let mode: &[u8] = if let Some(bytes) = snapshot {
            if berry_vmo_write(h, bytes.as_ptr(), 0, bytes.len()) != 0 {
                return None;
            }
            b"restore"
        } else {
            b"fresh"
        };
        let mut digits = [0; 10];
        let n = append_u64_dec(&mut digits, 0, generation as u64);
        let (child, lifecycle, output) = launch(image, &[mode, &digits[..n]], Some(&state))?;
        Some(Self {
            child,
            lifecycle,
            state,
            output,
        })
    }

    fn stop(self, console: Handle) -> bool {
        park_terminate(console, self.child.hp, b"warm early exit") && self.child.reap().is_ok()
    }

    /// The isolated child queues its one-byte result before PROBED. Read
    /// only its own stdout, never the driver's console or a supplied handle.
    fn observe(&self, generation: u32, console: Handle) -> Result<(), ColdReset> {
        let (mut byte, mut nb, mut nh) = (0u8, 1usize, 0usize);
        let mut obs = 0;
        if berry_channel_recv(
            self.output.0,
            &mut byte,
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) != 0
            || nb != 1
            || nh != 0
            || berry_object_wait_one(self.output.0, SIGNAL_READABLE, 0, &mut obs) != BERRY_ERR_AGAIN
        {
            return Err(ColdReset::InvalidAck);
        }
        eco_line(
            console,
            observed_edit(generation, byte).ok_or(ColdReset::InvalidAck)?,
        );
        Ok(())
    }

    fn send(&self, tag: u8) -> bool {
        let mut frame = [0; lc::FRAME_SZ];
        lc::encode_frame(&mut frame, tag, 0);
        classify_send(berry_channel_send(
            self.lifecycle.0,
            frame.as_ptr(),
            frame.len(),
            core::ptr::null(),
            0,
        )) == SendOutcome::Queued
    }

    #[inline(never)]
    fn receive(&self, deadline: u64) -> Result<Option<lc::Frame>, ColdReset> {
        let mut obs = 0;
        let h = self.lifecycle.0;
        match berry_object_wait_one(h, SIGNAL_READABLE, deadline, &mut obs) {
            BERRY_ERR_TIMEDOUT => return Ok(None),
            0 if now() < deadline => (),
            0 => return Ok(None),
            _ => return Err(ColdReset::InvalidAck),
        }
        let mut frame = [0; lc::FRAME_SZ];
        let (mut nb, mut nh) = (frame.len(), 0);
        if berry_channel_recv(
            h,
            frame.as_mut_ptr(),
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) != 0
            || nb != frame.len()
            || nh != 0
            || frame[1..4] != [0; 3]
        {
            return Err(ColdReset::InvalidAck);
        }
        Ok(Some(lc::decode_frame(&frame)))
    }

    fn fresh(image: (u64, u64), generation: u32, console: Handle) -> Option<Self> {
        let service = Self::spawn(image, generation, None)?;
        let end = now() + TIMEOUT_NS;
        if matches!(
            service.receive(end),
            Ok(Some(lc::Frame {
                tag: lc::TAG_UP,
                counter: 0
            }))
        ) && matches!(
            service.receive(end),
            Ok(Some(lc::Frame {
                tag: lc::TAG_BEAT,
                counter: 1
            }))
        ) {
            return Some(service);
        }
        service.stop(console);
        None
    }

    fn save(
        &self,
        plan: RestartPlan<'_, &Owned>,
        bytes: &mut [u8; SNAPSHOT],
    ) -> Result<u32, ColdReset> {
        if !self.send(lc::TAG_PAUSESV1) {
            return Err(ColdReset::InvalidAck);
        }
        let saved = self.receive(now() + TIMEOUT_NS)?;
        if saved.is_some()
            && berry_vmo_read(plan.state_vmo.0, bytes.as_mut_ptr(), 0, bytes.len()) != 0
        {
            return Err(ColdReset::Corrupt);
        }
        saved_counter(saved, bytes, plan.abi_revision, plan.schema_epoch)
    }

    fn confirm(&self, saved: u32, console: Handle) -> Result<RestartVerdict, ColdReset> {
        let end = now() + TIMEOUT_NS;
        let restore = Restored::check(saved, self.receive(end)?)?;
        eco_line(console, b"warm restored");
        let mut obs = 0;
        // Do not accept a queued unsolicited PROBED as the answer to our probe.
        if berry_object_wait_one(self.lifecycle.0, SIGNAL_READABLE, 0, &mut obs) != BERRY_ERR_AGAIN
            || !self.send(lc::TAG_PROBE)
        {
            return Err(ColdReset::InvalidAck);
        }
        let verdict = restore.confirm(self.receive(end)?)?;
        if berry_object_wait_one(self.child.hp, SIGNAL_TERMINATED, 0, &mut obs) != BERRY_ERR_AGAIN {
            return Err(ColdReset::InvalidAck);
        }
        eco_line(console, b"warm probed");
        Ok(verdict)
    }
}

impl Supervisor {
    fn step(&mut self, event: RestartEvent) -> Option<RestartState> {
        svcctl::restart_step(
            &mut self.state,
            &mut self.generation,
            &mut self.attempt,
            &mut self.elapsed,
            event,
            POLICY,
        )
        .ok()
    }

    #[inline(never)]
    fn restart(&mut self, plan: RestartPlan, console: Handle) -> Option<RestartReceipt> {
        let generation = plan.generation;
        let candidate = match &self.edits {
            Some(pair) => *pair.get(generation.checked_sub(1)? as usize)?,
            None => self.image,
        };
        self.step(RestartEvent::Request { generation })?;
        let old = self.service.take()?;
        let mut bytes = [0; SNAPSHOT];
        eco_line(console, b"warm pause");
        let save = old.save(plan.bind(&old.state), &mut bytes);
        if save.is_ok() {
            eco_line(console, b"warm verified");
        }
        if !old.stop(console) {
            return None;
        }
        eco_line(console, b"warm stopped");
        let reason = match save {
            Err(reason) => reason,
            Ok(saved) => {
                if let Some(next) = Instance::spawn(candidate, generation, Some(&bytes)) {
                    eco_line(console, b"warm spawned");
                    let confirmed = next.confirm(saved, console).and_then(|verdict| {
                        if self.edits.is_some() {
                            next.observe(generation, console)?;
                        }
                        Ok(verdict)
                    });
                    match confirmed {
                        Ok(verdict) => {
                            let diag = svcctl::ReadyDiag::new(
                                svcctl::ProductReadyState::Ready,
                                0,
                                0,
                                b"",
                            )?;
                            if self.step(RestartEvent::Ready { generation, diag })
                                != Some(RestartState::Healthy)
                            {
                                next.stop(console);
                                return None;
                            }
                            self.service = Some(next);
                            self.image = candidate;
                            return Some(RestartReceipt {
                                generation,
                                verdict,
                            });
                        }
                        Err(reason) => {
                            if !next.stop(console) {
                                return None;
                            }
                            reason
                        }
                    }
                } else {
                    ColdReset::InvalidAck
                }
            }
        };
        // Never label a zero-state fallback Healthy, even when it answers UP.
        self.step(match reason {
            ColdReset::SaveTimeout | ColdReset::RestoreTimeout | ColdReset::ProbeTimeout => {
                RestartEvent::Tick {
                    generation,
                    elapsed: POLICY.timeout_ticks,
                }
            }
            _ => RestartEvent::ResourceError { generation },
        })?;
        self.service = Some(Instance::fresh(self.image, generation, console)?);
        eco_line(console, b"warm cold up");
        Some(RestartReceipt {
            generation,
            verdict: RestartVerdict::ColdReset(reason),
        })
    }
}

#[inline(never)]
pub(super) fn arm(console: Handle, sentinel: (u64, u64)) -> Option<()> {
    let image = admitted_image(sentinel)?;
    // Validate the entire immutable pair before starting any process. The
    // existing production, sentinel and conflicting-mode guards run first.
    let edits = edit_pair(image, EDITS.map(|name| cpio_find(H_ROOTFS, name))).ok()?;
    if let Some(pair) = edits {
        for candidate in pair {
            checked_image(candidate)?;
        }
    }
    let service = Instance::fresh(image, 0, console)?;
    let Some((driver, control, output)) = launch(image, &[b"drive"], None) else {
        service.stop(console);
        return None;
    };
    // SAFETY: post_boot_checks runs once before the single-threaded serve loop.
    unsafe {
        ACTIVE = Some(Supervisor {
            image,
            edits,
            service: Some(service),
            state: RestartState::Idle,
            generation: 0,
            attempt: 0,
            elapsed: 0,
        });
        SVCCTL_RELOAD_CHILD = Some(driver);
    }
    SVCCTL_RELOAD_SVC.store(control.take(), Ordering::Relaxed);
    SVCCTL_RELOAD_OUT.store(output.take(), Ordering::Relaxed);
    eco_line(console, b"warm armed");
    Some(())
}

#[inline(never)]
pub(super) fn dispatch(req: Option<svcctl::SvcCtlReq>, q: Handle, console: Handle) -> Option<bool> {
    // SAFETY: the only call is on the supervisor thread, not during arm/finish.
    let active = unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE) };
    let denied = || Some(send_retry(q, [svcctl::ST_DENIED].as_ptr(), 1));
    let (Some(slot), Some(svcctl::SvcCtlReq::WarmRestart(plan))) = (active.as_mut(), req) else {
        return if active.is_some() || matches!(req, Some(svcctl::SvcCtlReq::WarmRestart(_))) {
            denied()
        } else {
            None
        };
    };
    if prod_form() || plan.slot != SLOT || plan.abi_revision != 1 || plan.schema_epoch != 1 {
        return denied();
    }
    if slot.generation.checked_add(1) != Some(plan.generation) {
        return Some(send_retry(q, [svcctl::ST_BAD].as_ptr(), 1));
    }
    let Some(reply) = slot.restart(plan, console).and_then(RestartReceipt::encode) else {
        eco_line(console, b"warm failed");
        return Some(send_retry(q, [svcctl::ST_BUSY].as_ptr(), 1));
    };
    Some(send_retry(q, reply.as_ptr(), reply.len()))
}

#[inline(never)]
pub(super) fn finish(console: Handle, code: i32) -> bool {
    // SAFETY: same thread, after driver reap; no request is being dispatched.
    let Some(slot) = (unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE) }).take() else {
        return false;
    };
    let control = SVCCTL_RELOAD_SVC.swap(0, Ordering::Relaxed);
    let stopped = slot.service.is_some_and(|svc| svc.stop(console));
    if berry_handle_close(control) == 0 && stopped && code == 0 {
        eco_line(console, b"warm done");
    } else {
        eco_line(console, b"warm failed");
    }
    true
}
