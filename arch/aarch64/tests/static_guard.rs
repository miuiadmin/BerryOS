//! Stage 1 guard: architecture code must not grow SDM660/marketing-model
//! physical constants.  Runtime bases belong to the DTB/SoC layers.

#[test]
fn aarch64_sources_have_no_sdm660_addresses() {
    const FORBIDDEN: [&str; 8] = [
        "0x0c1b_0000",
        "0x17a0_0000",
        "0x17a6_0000",
        "0x0c1b0000",
        "0x17a00000",
        "0x17a60000",
        "SDM660",
        "R11s",
    ];
    let sources = [
        include_str!("../src/boot.rs"),
        include_str!("../src/gic.rs"),
        include_str!("../src/lib.rs"),
        include_str!("../src/mmu.rs"),
        include_str!("../src/timer.rs"),
        include_str!("../src/uart.rs"),
        include_str!("../src/early_fdt.rs"),
    ];
    for source in sources {
        for needle in FORBIDDEN {
            assert!(!source.contains(needle), "arch source contains forbidden {needle}");
        }
    }
}
