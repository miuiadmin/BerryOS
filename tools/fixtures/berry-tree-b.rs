//! Test-only application for the tree-layout smoke (slot B: CONTACTS).
//! Never added to the platform catalog or release image. B launches after A
//! in the serial boot batch, so it witnesses A's same-name note and the
//! shared volatile root from the same boot.
use berry_sdk::{AppContext, Storage};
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
        Err(_) => println!("TREEB cross-invisible ok"),
    }
    Storage::write_all(b"NOTE.TXT", NOTE).unwrap();
    assert_eq!(Storage::read_all(b"NOTE.TXT", NOTE.len()).unwrap(), NOTE);
    println!("TREEB storage roundtrip ok");
    // The volatile tree is shared: A wrote tmp/TOKENA.TXT earlier in this
    // very boot (both boots), so B must read the exact shared bytes.
    assert_eq!(Storage::read_all(b"tmp/TOKENA.TXT", TOKEN.len()).unwrap(), TOKEN);
    println!("TREEB tmp shared ok");
    ExitCode::SUCCESS
}
