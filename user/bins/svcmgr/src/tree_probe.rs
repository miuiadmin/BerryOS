//! 生产形只读诊断：rootfs 显式使能时，沿启动器闲置的 stdin 槽交付独立会话。
//! 不注册反向 APP_SVC op、不借用按键权限、不导出标签。查询端只转交给 berryctl，
//! svcmgr 仅监督子进程、转发输出，不在失败时退回内置查询。
use super::*;

static CLIENT: AtomicU32 = AtomicU32::new(0);

pub(super) fn provision() -> Option<(Handle, Handle)> {
    if !prod_form() || gui_off() || DESKTOP_KEYS.load(Ordering::Relaxed) != 0 {
        return None;
    }
    let (off, 1) = cpio_find(H_ROOTFS, b"etc/tree-query")? else {
        return None;
    };
    let mut enabled = 0;
    if berry_vmo_read(H_ROOTFS, &mut enabled, off, 1) != 0 || enabled != b'1' {
        return None;
    }
    channel_pair_try()
}

// 只读使能绝不隐含动作权。调用点均须先持有 provision 发出的同一会话端。
pub(super) fn activate_enabled() -> bool {
    let Some((off, 1)) = cpio_find(H_ROOTFS, b"etc/tree-activate") else { return false; };
    let mut flag = 0;
    berry_vmo_read(H_ROOTFS, &mut flag, off, 1) == 0 && flag == b'1'
}

// 模式 2 只签发翻页能力。锚来自只读 rootfs，绝不采信请求方自带的公钥。
// 伴签独立存放；缺件或尺寸漂移均退回只读，不升级为模式 1。
pub(super) fn adjust_env(out: &mut [u8; 82]) -> bool {
    let Some((off, 1)) = cpio_find(H_ROOTFS, b"etc/tree-activate") else { return false; };
    let mut flag = 0;
    if berry_vmo_read(H_ROOTFS, &mut flag, off, 1) != 0 || flag != b'2' { return false; }
    let Some((pk, 32)) = cpio_find(H_ROOTFS, b"etc/trust-pk") else { return false; };
    if !matches!(cpio_find(H_ROOTFS, b"etc/tree-adjust.sig"), Some((_, 64))) { return false; }
    let mut bytes = [0; 32];
    if berry_vmo_read(H_ROOTFS, bytes.as_mut_ptr(), pk, 32) != 0 { return false; }
    out[..18].copy_from_slice(b"BERRY_TREE_QUERY=2");
    let digits = b"0123456789abcdef";
    for (pair, b) in out[18..].chunks_exact_mut(2).zip(bytes) {
        pair[0] = digits[(b >> 4) as usize];
        pair[1] = digits[(b & 15) as usize];
    }
    true
}

fn signature() -> Option<Handle> {
    let (off, 64) = cpio_find(H_ROOTFS, b"etc/tree-adjust.sig")? else { return None; };
    let mut bytes = [0; 64];
    let mut src = 0;
    if berry_vmo_read(H_ROOTFS, bytes.as_mut_ptr(), off, 64) != 0
        || berry_vmo_create(4096, 0, &mut src) != 0 { return None; }
    let mut rd = 0;
    let ok = berry_vmo_commit(src, 0, 4096) == 0
        && berry_vmo_write(src, bytes.as_ptr(), 0, 64) == 0
        && berry_handle_duplicate(src, RIGHT_READ | RIGHT_TRANSFER, &mut rd) == 0;
    close(src);
    ok.then_some(rd)
}

fn text_signature() -> Option<Handle> {
    let (off, 64) = cpio_find(H_ROOTFS, b"etc/tree-text-edit.sig")? else { return None; };
    let mut bytes = [0; 64]; let mut src = 0; let mut rd = 0;
    if berry_vmo_read(H_ROOTFS, bytes.as_mut_ptr(), off, 64) != 0
        || berry_vmo_create(4096, 0, &mut src) != 0
        || berry_vmo_commit(src, 0, 4096) != 0
        || berry_vmo_write(src, bytes.as_ptr(), 0, 64) != 0
        || berry_handle_duplicate(src, RIGHT_READ | RIGHT_TRANSFER, &mut rd) != 0 { close(src); return None; }
    close(src); Some(rd)
}

fn close(h: Handle) {
    if h != 0 {
        let _ = berry_handle_close(h);
    }
}

// 只保留尚未转交的客户端端。launcher 重装时，新会话排到旧驱动回收以后。
pub(super) fn replace(h: Handle) {
    close(CLIENT.swap(h, Ordering::Relaxed));
}

// 单线程 supervise 独占；退出信号与输出可读独立等待，避免 EOF 与退出竞争。
pub(super) struct Probe {
    pub(super) child: ChildHandles,
    pub(super) out: Handle,
}

#[inline(never)]
pub(super) fn tree_steady_arm(console: Handle) -> Option<Probe> {
    let client = CLIENT.swap(0, Ordering::Relaxed);
    if client == 0 { return None; }
    let Some(((off, len), (out, tx))) = cpio_find(H_ROOTFS, b"bin/berryctl")
        .and_then(|entry| channel_pair_try().map(|pair| (entry, pair))) else {
        close(client);
        eco_note(console, b"tq error");
        return None;
    };
    let adjust = adjust_env(&mut [0; 82]);
    let text_edit = !adjust && matches!(cpio_find(H_ROOTFS, b"etc/tree-text-edit.txt"), Some((_, len)) if len > 0 && len <= 128)
        && cpio_find(H_ROOTFS, b"etc/tree-text-edit.sig").is_some();
    let mut text_buf = [0u8; 128];
    let text_len = if text_edit {
        let Some((text_off, raw_len)) = cpio_find(H_ROOTFS, b"etc/tree-text-edit.txt") else { return None; };
        let text_len = usize::try_from(raw_len).ok()?.min(128);
        if text_len == 0 || berry_vmo_read(H_ROOTFS, text_buf.as_mut_ptr(), text_off, text_len) != 0 { return None; }
        text_len
    } else { 0 };
    let sig = if adjust {
        let Some(h) = signature() else {
            close(client); close(tx); close(out);
            eco_note(console, b"tq error");
            return None;
        };
        h
    } else if text_edit {
        let Some(h) = text_signature() else {
            close(client); close(tx); close(out);
            eco_note(console, b"tq error");
            return None;
        };
        h
    } else { 0 };
    let gifts = [client, sig];
    let text_arg = &text_buf[..text_len];
    let args: &[&[u8]] = if adjust {
        &[b"tree-query", b"3", b"103", b"--adjust", b"auto", b"1"]
    } else if text_edit {
        &[b"tree-query", b"3", b"103", b"--text-edit", b"auto", text_arg]
    } else if activate_enabled() {
        &[b"tree-query", b"3", b"103", b"--activate", b"--focus"]
    } else {
        &[b"tree-query", b"3", b"103"]
    };
    let child = spawn_rootfs_elf(H_ROOTFS, &SpawnSpec {
        name: b"bin/berryctl", data_off: off, data_len: len,
        stdout: tx, stack_pages: 16, stdin_feed: Some(&[]), stdin_handle: None,
        args,
        extra_gifts: &gifts[..if adjust || text_edit { 2 } else { 1 }],
        mmio_vmo: None, mmio_va: 0, intent: 0, force_eager: false,
        env: &[], boot_role: false,
    });
    close(tx); // stdout 只被 dup，extra gift 则随 env send 移交。
    match child {
        Ok(child) => {
            eco_note(console, b"tq prod armed");
            Some(Probe { child, out })
        }
        Err(()) => {
            if !matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated)) { close(client); close(sig); }
            close(out);
            eco_note(console, b"tq error");
            None
        }
    }
}

#[inline(never)]
pub(super) fn tick(slot: &mut Option<Probe>, console: Handle) {
    if let Some(probe) = slot {
        let mut obs = 0;
        let exited = berry_object_wait_one(probe.child.hp, SIGNAL_TERMINATED, 0, &mut obs) == 0
            && obs & SIGNAL_TERMINATED != 0;
        // 先观察死亡再排干，避免最后一帧在 recv 与 poll 之间入队而丢失。
        for _ in 0..16 {
            let mut data = [0; 256];
            let mut hs = [0; 8];
            let mut n = data.len();
            let mut nh = hs.len();
            if berry_channel_recv(probe.out, data.as_mut_ptr(), &mut n, hs.as_mut_ptr(), &mut nh) != 0 { break; }
            for &h in &hs[..nh] { close(h); }
            if n != 0 { let _ = send_retry(console, data.as_ptr(), n); }
        }
        if !exited { return; }
        let ok = probe.child.reap() == Ok(0);
        close(probe.out);
        *slot = None;
        eco_note(console, if ok { b"tq done" } else { b"tq error" });
    }
    if CLIENT.load(Ordering::Relaxed) != 0 { *slot = tree_steady_arm(console); }
}
