//! Freeze the checked-in syscall surface at host build time. The packer
//! itself needs neither the source checkout, Python, nor an external nm.
use std::{env, path::PathBuf, process::Command};

fn main() {
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("syscalls.rs");
    let status = Command::new("python3")
        .args(["-B", "../mkapp_syscalls.py"])
        .arg(dest)
        .status()
        .expect("mkapp: Python 3.11+ required to generate the syscall gate");
    assert!(status.success(), "mkapp: syscall gate generation failed");
}
