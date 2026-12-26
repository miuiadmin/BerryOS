//! Disposable EFI smoke client. Never included in a product manifest.
use berry_policy::read_tier_projection;
use berry_sys::{berry_pressure_commit, RuntimePressureAbi};

#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn main() {
    let auth = berry_libc::io::self_proc_h();
    let base = read_tier_projection(auth).expect("initial TierReceipt");
    assert!(base.gui_enabled());
    let mut gen = base.receipt.gen;
    // Nominal -> critical -> emergency -> nominal. Read after each op=8 via
    // the exact same op=10 projection used at GUI startup. No GUI hot reload.
    for thermal_level in [0, 4, 5, 0] {
        let pressure = RuntimePressureAbi {
            thermal_level,
            battery_pct: 100,
            ..Default::default()
        };
        assert_eq!(berry_pressure_commit(auth, &pressure), 0);
        let p = read_tier_projection(auth).expect("post-commit TierReceipt");
        gen = gen.wrapping_add(1);
        assert_eq!(p.receipt.gen, gen);
        assert_eq!(p.receipt.thermal_level, thermal_level);
        println!(
            "TIERPRESS op=8 gen={} thermal={} effects={} projected={}",
            gen, p.receipt.thermal_level, p.receipt.effects_tier, p.effects.tier as u8
        );
    }
    println!("TIERPRESS ok");
}
