#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsGrant {
    Absent,
    Sandbox,
    Main,
    TerminalMain,
}

// justfile build-user 的真实入口；tools/rootfs-manifest.toml 决定入镜像的包。
pub const PRELOADS: [(&str, &str, FsGrant); 7] = [
    ("APPDEMO", "bin/appdemo", FsGrant::Main),
    ("BROWSER", "bin/browser", FsGrant::Main),
    ("CAMERA", "bin/camera", FsGrant::Main),
    ("FILES", "bin/files", FsGrant::Main),
    ("PHOTOS", "bin/photos", FsGrant::Main),
    ("SETTINGS", "bin/settings", FsGrant::Main),
    ("TERMINAL", "bin/berry-term", FsGrant::TerminalMain),
];
