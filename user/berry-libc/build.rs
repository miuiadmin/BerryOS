// Refresh this crate-local snapshot with `python3 tools/sync-uname-version.py --write`.
fn main() {
    println!("cargo:rerun-if-changed=uname-release.txt");
    let source = std::fs::read_to_string("uname-release.txt").expect("read packaged uname-release.txt");
    let version = source.strip_suffix('\n').expect("uname-release.txt must end in LF");
    assert!(
        !version.is_empty() && version.len() <= 64
            && version.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)),
        "invalid uname-release.txt system version"
    );
    println!("cargo:rustc-env=BERRY_UNAME_RELEASE_SNAPSHOT={version}");
}
