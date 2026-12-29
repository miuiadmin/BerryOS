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

// 生产形一次会话只装一种伴签。文件冲突、尺寸异常或缺锚全部降为只读。
// 模式 1 携完整 TE 夹具时仅换客户端为拒绝探针，launcher 仍走原 activate 无锚路径。
const ADJUST_SIG: &[u8] = b"etc/tree-adjust.sig";
const EDIT_SIG: &[u8] = b"etc/tree-text-edit.sig";
const EDIT_TEXT: &[u8] = b"etc/tree-text-edit.txt";
const SWIPE: &[u8] = b"etc/tree-swipe";
const SWIPE_LEN: usize = gp::tree_query::swipe::SIGNED_LEN;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route { Read, Activate, Adjust, Clock, Search, Probe, Swipe }

fn route() -> Route {
    let Some((off, 1)) = cpio_find(H_ROOTFS, b"etc/tree-activate") else { return Route::Read; };
    let mut flag = 0;
    if berry_vmo_read(H_ROOTFS, &mut flag, off, 1) != 0 { return Route::Read; }
    let size = |name| cpio_find(H_ROOTFS, name).map(|(_, n)| n);
    // TS has its own grant, never inferred from TA2, a page role or a flag.
    // The 124-byte read-only gift is the exact signed envelope, not a key.
    if let Some(len) = size(SWIPE) {
        let mut form = [0; svcctl::FORM_CAP];
        let h = H_VER_EFF.load(Ordering::Relaxed);
        return if flag == b'2' && len == SWIPE_LEN as u64 && size(ADJUST_SIG).is_none()
            && size(EDIT_SIG).is_none() && size(EDIT_TEXT).is_none() && size(b"etc/tree-search").is_none()
            && berry_vmo_read(h, form.as_mut_ptr(), svcctl::FORM_OFF as u64, form.len()) == 0
            && svcmgr::product_ready::swipe_desktop(&form, h == H_VER) {
            Route::Swipe
        } else { Route::Read };
    }
    // 独立选择器精确匹配；配置不完整时不能退回到改时钟或点击。
    if let Some((offset, len)) = cpio_find(H_ROOTFS, b"etc/tree-search") {
        let mut b = 0;
        return if len == 1 && berry_vmo_read(H_ROOTFS, &mut b, offset, 1) == 0 && b == b'1'
            && flag == b'2' && size(ADJUST_SIG).is_none() && size(EDIT_SIG) == Some(64)
            && matches!(size(EDIT_TEXT), Some(1..=32)) {
            Route::Search
        } else { Route::Read };
    }
    match (flag, size(ADJUST_SIG), size(EDIT_SIG), size(EDIT_TEXT)) {
        (b'1', None, None, None) => Route::Activate,
        (b'1', None, Some(64), Some(1..=128)) => Route::Probe,
        (b'2', Some(64), None, None) => Route::Adjust,
        (b'2', None, Some(64), Some(1..=128)) => Route::Clock,
        _ => Route::Read,
    }
}

// 2 + 64 位十六进制仍为原 TA2；2t + 64 位仅给时钟 TE。锚永不来自客户端。
fn signed_env(route: Route, out: &mut [u8; 83]) -> Option<&[u8]> {
    let prefix: &[u8] = match route {
        Route::Adjust => b"BERRY_TREE_QUERY=2",
        Route::Clock => b"BERRY_TREE_QUERY=2t",
        Route::Search => b"BERRY_TREE_QUERY=2s",
        Route::Swipe => b"BERRY_TREE_QUERY=2w",
        _ => return None,
    };
    let (pk, 32) = cpio_find(H_ROOTFS, b"etc/trust-pk")? else { return None; };
    let mut bytes = [0; 32];
    if berry_vmo_read(H_ROOTFS, bytes.as_mut_ptr(), pk, 32) != 0 { return None; }
    let line = &mut out[..prefix.len() + 64];
    line[..prefix.len()].copy_from_slice(prefix);
    let digits = b"0123456789abcdef";
    for (pair, b) in line[prefix.len()..].chunks_exact_mut(2).zip(bytes) {
        pair[0] = digits[(b >> 4) as usize];
        pair[1] = digits[(b & 15) as usize];
    }
    Some(line)
}

pub(super) fn query_env(out: &mut [u8; 83]) -> &[u8] {
    match route() {
        Route::Activate | Route::Probe => b"BERRY_TREE_QUERY=activate",
        r => signed_env(r, out).unwrap_or(b"BERRY_TREE_QUERY=1"),
    }
}

fn signature(path: &[u8]) -> Option<Handle> {
    let (off, len) = cpio_find(H_ROOTFS, path)?;
    let n = if path == SWIPE { SWIPE_LEN } else { 64 };
    if len != n as u64 { return None; }
    let mut bytes = [0; SWIPE_LEN];
    let mut src = 0;
    if berry_vmo_read(H_ROOTFS, bytes.as_mut_ptr(), off, n) != 0
        || berry_vmo_create(4096, 0, &mut src) != 0 { return None; }
    let mut rd = 0;
    let ok = berry_vmo_commit(src, 0, 4096) == 0
        && berry_vmo_write(src, bytes.as_ptr(), 0, n) == 0
        && berry_handle_duplicate(src, RIGHT_READ | RIGHT_TRANSFER, &mut rd) == 0;
    close(src);
    ok.then_some(rd)
}

fn edit_text(buf: &mut [u8; gp::tree_query::TEXT_EDIT_MAX]) -> Option<&[u8]> {
    let (off, n) = cpio_find(H_ROOTFS, EDIT_TEXT)?;
    let text = buf.get_mut(..usize::try_from(n).ok()?)?;
    if text.is_empty() || berry_vmo_read(H_ROOTFS, text.as_mut_ptr(), off, text.len()) != 0
        || text.contains(&0) || core::str::from_utf8(text).is_err() { return None; }
    Some(text)
}

fn close(h: Handle) {
    if h != 0 {
        let _ = berry_handle_close(h);
    }
}

pub(super) fn product_locked() -> bool {
    // 缺策略件 = 既有 dev 默认（零漂移）；在场后的空档/超帽/读败/坏档保守锁死
    // 与档位语义全在 lib 纯判定 `admission::policy_locked`（host 单测盖）。
    let Some((off, len)) = cpio_find(H_ROOTFS, b"etc/load-policy.toml") else {
        return false;
    };
    let mut buf = [0u8; berry_crypto::admit::POLICY_SRC_MAX];
    let mut src: Option<&[u8]> = None;
    if len > 0 && len <= berry_crypto::admit::POLICY_SRC_MAX as u64 {
        let n = len as usize;
        if berry_vmo_read(H_ROOTFS, buf.as_mut_ptr(), off, n) == 0 {
            src = Some(&buf[..n]);
        }
    }
    svcmgr::admission::policy_locked(len, src)
}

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
    let mut route = route();
    if matches!(route, Route::Clock | Route::Search | Route::Adjust | Route::Swipe) && signed_env(route, &mut [0; 83]).is_none() {
        route = Route::Read;
    }
    let failed = || {
        close(client); close(tx); close(out);
        eco_note(console, b"tq error");
        None
    };
    let mut text_buf = [0; gp::tree_query::TEXT_EDIT_MAX];
    let (args, sig_path): (&[&[u8]], Option<&[u8]>) = match route {
        Route::Swipe => (&[b"tree-query", b"3", b"103", b"--swipe"], Some(SWIPE)),
        Route::Adjust => (&[b"tree-query", b"3", b"103", b"--adjust", b"auto", b"1"], Some(ADJUST_SIG)),
        Route::Clock | Route::Search | Route::Probe => {
            let Some(text) = edit_text(&mut text_buf) else { return failed(); };
            let action: &[u8] = match route {
                Route::Probe => b"--probe-text-edit",
                Route::Search => b"--text-input",
                _ => b"--text-edit",
            };
            (&[b"tree-query", b"3", b"103", action, b"auto", text], Some(EDIT_SIG))
        }
        Route::Activate => (&[b"tree-query", b"3", b"103", b"--activate", b"--focus"], None),
        Route::Read => (&[b"tree-query", b"3", b"103"], None),
    };
    let sig = if let Some(path) = sig_path {
        let Some(h) = signature(path) else { return failed(); };
        h
    } else { 0 };
    let gifts = [client, sig];
    let child = spawn_rootfs_elf(H_ROOTFS, &SpawnSpec {
        name: b"bin/berryctl", data_off: off, data_len: len,
        stdout: tx, stack_pages: 16, stdin_feed: Some(&[]), stdin_handle: None,
        args,
        extra_gifts: &gifts[..if sig != 0 { 2 } else { 1 }],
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
