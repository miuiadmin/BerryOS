//! `berry-x86` 的 host 可测面：零依赖模块（只用 `core`），bin 经 `berry_x86::` 消费。
//! 先例：`berry-hal-x86_64` 注释"自主工作区迁出成独立 crate（host 可测）"——
//! 本 lib 是同一思路，但不另起 crate（bin 和 lib 同包，Cargo 原生支持）。
#![cfg_attr(not(test), no_std)]

pub mod frame;
pub mod pagetab;
pub mod aspace;

/// 生产侧 `TableSource`：刀 1 的 `FrameAlloc` 分页并清零。调用方契约：恒等映射、
/// IRQ 屏蔽内（`FrameAlloc` 单写者）。
impl pagetab::TableSource for (&mut frame::FrameAlloc, &mut frame::Bitmask) {
    fn alloc_table(&mut self) -> Option<usize> {
        let pa = self.0.alloc(self.1)?;
        // SAFETY: 恒等映射下 pa 是刚分配的 4K 页，直接写。
        unsafe { core::ptr::write_bytes(pa as *mut u64, 0, 512) };
        Some(pa)
    }
}
