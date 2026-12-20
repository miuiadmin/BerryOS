//! Test-only application for the tree-layout smoke (slot A: APPQUIET).
//! Never added to the platform catalog or release image.
use berry_sdk::{AppContext, Storage, StorageErr};
use std::process::ExitCode;

berry_sdk::app_entry!("bin/appquiet", run);

const NOTE: &[u8] = b"tree-a-boot-payload";
const TOKEN: &[u8] = b"shared-token-a";

fn run(_: &AppContext) -> ExitCode {
    assert!(Storage::available());
    // Prior boot: boot 1 sees noent, boot 2 must read the exact same bytes
    // the first boot committed to the volume.
    match Storage::read_all(b"NOTE.TXT", NOTE.len()) {
        Ok(prior) => {
            assert_eq!(prior, NOTE);
            println!("TREEA prior=survived");
        }
        Err(StorageErr::NotFound) => println!("TREEA prior=absent"),
        Err(err) => {
            println!("TREEA error prior={err:?}");
            return ExitCode::FAILURE;
        }
    }
    Storage::write_all(b"NOTE.TXT", NOTE).unwrap();
    assert_eq!(Storage::read_all(b"NOTE.TXT", NOTE.len()).unwrap(), NOTE);
    println!("TREEA storage roundtrip ok");
    // The volatile tree: never visible across boots, always writable here.
    assert!(!Storage::exists(b"tmp/TOKENA.TXT").unwrap());
    Storage::write_all(b"tmp/TOKENA.TXT", TOKEN).unwrap();
    assert_eq!(Storage::read_all(b"tmp/TOKENA.TXT", TOKEN.len()).unwrap(), TOKEN);
    println!("TREEA tmp volatile-write ok");
    ExitCode::SUCCESS
}
