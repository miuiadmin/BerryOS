//! Disposable EFI smoke client. Never included in a product manifest.
use berry_policy::read_tier_projection;
use berry_power::{PressureCommitResult, PressureCommitter, PressureError, PressureInputs};
use berry_sys::{berry_pressure_commit, berry_tier_receipt_read, BERRY_ERR_AGAIN};
use core::cell::Cell;

#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn main() {
    let auth = berry_libc::io::self_proc_h();
    let base = read_tier_projection(auth).expect("initial TierReceipt");
    assert!(base.gui_enabled());
    let mut gen = base.receipt.gen;
    let mut pm = PressureCommitter::new();
    let writes = Cell::new(0u32);
    let reads = Cell::new(0u32);
    let lose_ack = Cell::new(false);
    let mut submit = |abi: &berry_sys::RuntimePressureAbi| {
        writes.set(writes.get() + 1);
        let status = berry_pressure_commit(auth, abi);
        lose_ack.set(status == 0 && abi.thermal_level == 4);
        status
    };
    let mut receive = |receipt: &mut berry_sys::TierReceipt| {
        reads.set(reads.get() + 1);
        let status = berry_tier_receipt_read(auth, receipt);
        assert_eq!(status, 0);
        // Discard one genuine post-write observation inside this test client.
        // No new kernel op, feature, fault flag or product entry is needed.
        if lose_ack.replace(false) {
            BERRY_ERR_AGAIN
        } else {
            status
        }
    };
    // A preceding UART writer need not have ended with a newline. Establish
    // a record boundary, not a permissive host-side prefix match.
    println!("\nTIERACK base={gen}");
    for thermal_level in [0, 4, 5, 0] {
        let mut inputs = PressureInputs::nominal();
        inputs.thermal_level = Some(thermal_level);
        let result = pm.commit(&inputs, &mut submit, &mut receive);
        let p = read_tier_projection(auth).expect("post-commit TierReceipt");
        gen = gen.checked_add(1).unwrap();
        assert_eq!(p.receipt.gen, gen);
        assert_eq!(p.receipt.thermal_level, thermal_level);
        if thermal_level == 4 {
            assert_eq!(
                result,
                PressureCommitResult::Unconfirmed {
                    expected: gen,
                    reason: PressureError::ReceiptReadFailed(BERRY_ERR_AGAIN),
                }
            );
            assert_eq!(pm.generation(), gen - 1);
            println!(
                "TIERACK lost applied={gen} last={} writes={}",
                pm.generation(),
                writes.get()
            );
            let recovered = pm.commit(&inputs, &mut submit, &mut receive);
            assert_eq!(recovered, PressureCommitResult::Reconciled { gen });
            let repeated = pm.commit(&inputs, &mut submit, &mut receive);
            assert_eq!(repeated, PressureCommitResult::Unchanged { gen });
            assert_eq!(writes.get(), 2);
            println!("TIERACK synced gen={gen} writes={}", writes.get());
        } else {
            assert!(matches!(result, PressureCommitResult::Committed { gen: n, .. } if n == gen));
        }
        assert_eq!(pm.last_receipt(), Some(p.receipt));
        println!(
            "TIERPRESS op=8 gen={} thermal={} effects={} projected={}",
            gen, p.receipt.thermal_level, p.receipt.effects_tier, p.effects.tier as u8
        );
    }
    assert_eq!((writes.get(), reads.get()), (4, 10));
    println!(
        "TIERACK complete writes={} reads={}",
        writes.get(),
        reads.get()
    );
    println!("TIERPRESS ok");
}
