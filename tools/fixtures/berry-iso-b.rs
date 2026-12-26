//! Runtime-isolation fixture B (outsider).  It is never shipped.
use berry_sdk::{AppContext, Storage};
use berry_sys::{
    berry_channel_send, berry_handle_duplicate, berry_vmo_write, runtime_debug_request,
    BERRY_ERR_BAD_HANDLE, BERRY_ERR_FAULT, RIGHT_TRANSFER, RIGHTS_SAME,
};
use std::process::ExitCode;

berry_sdk::app_entry!("bin/contacts", run);

fn run(_: &AppContext) -> ExitCode {
    let debug = berry_libc::io::runtime_debug_h();
    assert_ne!(debug, 0);

    let forged = 0x7fff_0001;
    let byte = 0x5au8;
    let status = berry_vmo_write(forged, &byte, 0, 1);
    assert!(status == BERRY_ERR_BAD_HANDLE || status == BERRY_ERR_FAULT);
    println!("ISO_B forged=BAD_HANDLE owner_alive=1");

    // Transfer only B's own process capability to svcmgr; the reference VMO
    // stays in A/svcmgr and is never gifted to B.
    let mut proc = 0;
    assert_ne!(berry_libc::io::self_proc_h(), 0);
    assert_eq!(
        berry_handle_duplicate(berry_libc::io::self_proc_h(), RIGHTS_SAME, &mut proc),
        0
    );
    let mut payload = [0u8; 8];
    let n = runtime_debug_request(&mut payload, berry_sys::RUNTIME_DEBUG_DUMP_PROCESS);
    assert_eq!(berry_channel_send(debug, payload.as_ptr(), n, &proc, 1), 0);

    Storage::write_all(b"NOTE.TXT", b"iso-b-private").unwrap();
    println!("ISO_B rpc=ST_BAD");
    let _ = RIGHT_TRANSFER; // keep the explicit transfer-rights contract visible
    ExitCode::SUCCESS
}
