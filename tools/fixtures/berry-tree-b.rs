//! Test-only application for the tree-layout smoke (slot B: CONTACTS).
//! Never added to the platform catalog or release image. B launches after A
//! in the serial boot batch, so it witnesses A's same-name note and the
//! shared volatile root from the same boot.
mod fork_check;
use berry_libc::io::fs_h;
use berry_sdk::{AppContext, Storage, StorageErr};
use std::process::ExitCode;

berry_sdk::app_entry!("bin/contacts", run);

const NOTE: &[u8] = b"tree-b-boot-payload";
const TOKEN: &[u8] = b"shared-token-a";

fn run(_: &AppContext) -> ExitCode {
    assert!(Storage::available());
    // The structural isolation witness: A's same-name NOTE.TXT lives under
    // DATA\0APPQUIET and is unreachable through B's endpoint. Boot 1 sees
    // nothing (A already wrote); boot 2 sees B's own persisted note.
    match Storage::read_all(b"NOTE.TXT", NOTE.len()) {
        Ok(prior) => {
            assert_eq!(prior, NOTE);
            println!("TREEB prior=survived");
        }
        Err(StorageErr::NotFound) => println!("TREEB cross-invisible ok"),
        Err(err) => {
            println!("TREEB error prior={err:?}");
            return ExitCode::FAILURE;
        }
    }
    // DATA 是 SDK 禁用的私有根前缀。这里验证路径门；B 已持有自己的 fs
    // 授权，NotGranted 反而意味着端点异常。A 的字节由宿主直接读卷复核。
    match Storage::write_all(b"DATA/APPQUIET/NOTE.TXT", NOTE) {
        Err(StorageErr::InvalidPath) => println!("TREEB cross-write=InvalidPath"),
        result => {
            println!("TREEB error cross-write={result:?}");
            return ExitCode::FAILURE;
        }
    }
    // B now bypasses only the SDK path preflight and sends a valid fsproto
    // frame naming A's physical FAT tree.  fsmgr must echo the txid and return
    // ST_BAD at the real IPC owner boundary; this is distinct from NotFound.
    fork_check::cross_domain_write(fs_h(), b"SBX.\0APPQUIET\0NOTE.TXT");
    println!("TREEB cross-ipc=ST_BAD");
    Storage::write_all(b"NOTE.TXT", NOTE).unwrap();
    assert_eq!(Storage::read_all(b"NOTE.TXT", NOTE.len()).unwrap(), NOTE);
    println!("TREEB storage roundtrip ok");
    // The volatile tree is shared: A wrote tmp/TOKENA.TXT earlier in this
    // very boot (both boots), so B must read the exact shared bytes.
    assert_eq!(
        Storage::read_all(b"tmp/TOKENA.TXT", TOKEN.len()).unwrap(),
        TOKEN
    );
    println!("TREEB tmp shared ok");
    ExitCode::SUCCESS
}
