//! fsmgr FAT 落盘层的宿主挂具：把 `user/bins/fsmgr/src/fat.rs` 与 `dispatch.rs` **原样**编进来。
//! 它只从自己的 crate 里拿一个 `trap`；内核出口全走 `berry_sys`（= 这里的假内核）。

/// 真件里是死循环/停机；宿主上直接炸出来——走到这里就是被测物的内部不变量破了。
pub fn trap() -> ! {
    panic!("fsmgr 的 fat.rs / dispatch.rs 调了 trap()：内部不变量破")
}

#[path = "../../../src/fat.rs"]
pub mod fat;

#[path = "../../../src/dispatch.rs"]
pub mod dispatch;

// Lease bookkeeping is pure bounded state and can run in the same host
// harness as the FAT/dispatch model; the bare-metal service uses this exact
// module, so admission/release tests do not rely on a second implementation.
#[path = "../../../src/lease.rs"]
pub mod lease;
