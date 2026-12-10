//! 对抗边界：回收与碎片。会话句柄不可复制（编译期断言）、回收口与 fork 的全有全无、
//! 碎片复用不伤幸存者、共享尾块的 COW 执法、失败的 append 不留半截。
//! 期望值按池语义手算，不从被测的池里读。

use super::*;
use core::marker::PhantomData;

/// 编译期探针：`Session` 一旦实现 `Copy`，`check` 就有两个候选，编译不过。
/// 断言成立时带约束的那一条实现恰好用不上，所以这两个探针允许「没人用」。
#[allow(dead_code)]
struct CopyProbe<T: ?Sized>(PhantomData<T>);
#[allow(dead_code)]
trait IfCopy {
    fn check(&self) {}
}
trait Always {
    fn check(&self) {}
}
impl<T: Copy + ?Sized> IfCopy for CopyProbe<T> {}
impl<T: ?Sized> Always for CopyProbe<T> {}

/// 编译期探针：`Session` 一旦实现 `Clone`，`probe` 就有两个候选，编译不过。
#[allow(dead_code)]
struct CloneProbe<T: ?Sized>(PhantomData<T>);
#[allow(dead_code)]
trait IfClone {
    fn probe(&self) {}
}
trait AlwaysToo {
    fn probe(&self) {}
}
impl<T: Clone + ?Sized> IfClone for CloneProbe<T> {}
impl<T: ?Sized> AlwaysToo for CloneProbe<T> {}

#[test]
fn a_session_is_neither_copy_nor_clone() {
    CopyProbe::<Session>(PhantomData).check();
    CloneProbe::<Session>(PhantomData).probe();
    // 复制出来的视图不带引用计数：两份各回收一次，块就在别人还持着的时候回了空闲表，
    // 下一个会话分到的就是它——所以只能移动，移动之后旧的变量名作废。
    let mut pool = KvPool::<4>::new();
    let mut s = Session::empty();
    s.append(&mut pool, 1).unwrap();
    let mut s = s;
    s.append(&mut pool, 2).unwrap();
    assert_eq!(pool.block_tokens(0).unwrap(), &[1, 2]);
    assert_eq!(s.drop_by(&mut pool), Ok(()));
    assert_eq!(pool.live_blocks(), 0);
}

#[test]
fn drop_by_empties_the_session_even_when_a_block_id_is_stale() {
    let mut pool = KvPool::<8>::new();
    let mut s = Session::empty();
    for i in 0..20u32 {
        s.append(&mut pool, i).unwrap(); // 块 0、1
    }
    let mut f = s.fork_prefix(&mut pool, 1).unwrap(); // 块 0 引用计数 2
    // 坏账：块 1 在 s 不知情时已经被回收（等价于别处多放了一次）。
    pool.release(1).unwrap();
    assert_eq!(s.drop_by(&mut pool), Err(PoolError::BadBlock));
    assert_eq!(s.block_len(), 0, "回收口返回时会话必为空");
    assert_eq!(pool.refs(0), Ok(1), "块 0 只放了一次：f 那一份还在");
    assert_eq!(pool.live_blocks(), 1);
    // 重试是空操作——不再动引用计数。头一版在这里会再放一遍块 0，把 f 还持着的块放掉。
    assert_eq!(s.drop_by(&mut pool), Ok(()));
    assert_eq!(pool.refs(0), Ok(1));
    f.drop_by(&mut pool).unwrap();
    assert_eq!(pool.live_blocks(), 0);
}

#[test]
fn fork_prefix_gives_back_what_it_acquired_when_it_fails_halfway() {
    let mut pool = KvPool::<8>::new();
    let mut s = Session::empty();
    for i in 0..20u32 {
        s.append(&mut pool, i).unwrap();
    }
    pool.release(1).unwrap(); // 坏账：第二个块号已经不在池里
    assert_eq!(s.fork_prefix(&mut pool, 2).err(), Some(PoolError::BadBlock));
    assert_eq!(pool.refs(0), Ok(1), "半途失败要回滚：块 0 不留下多出来的引用");
    assert_eq!(pool.live_blocks(), 1);
    // 原会话回收时报同一个错，但照常清空。
    assert_eq!(s.drop_by(&mut pool), Err(PoolError::BadBlock));
    assert_eq!(s.block_len(), 0);
    assert_eq!(pool.live_blocks(), 0);
}

#[test]
fn dropping_twice_releases_nothing_the_second_time() {
    let mut pool = KvPool::<8>::new();
    let mut s = Session::empty();
    for i in 0..20u32 {
        s.append(&mut pool, i).unwrap();
    }
    let mut f = s.fork_prefix(&mut pool, 2).unwrap(); // 两块都共享，引用计数 2
    s.drop_by(&mut pool).unwrap();
    assert_eq!((pool.refs(0), pool.refs(1)), (Ok(1), Ok(1)));
    assert_eq!(s.drop_by(&mut pool), Ok(()));
    assert_eq!(s.drop_by(&mut pool), Ok(()));
    assert_eq!((pool.refs(0), pool.refs(1)), (Ok(1), Ok(1)), "第二次起是空操作");
    assert_eq!(pool.live_blocks(), 2, "f 还持着，两块都还在");
    f.drop_by(&mut pool).unwrap();
    assert_eq!(pool.live_blocks(), 0, "最后一份放掉，两块都回空闲表");
}

#[test]
fn a_block_is_reclaimed_exactly_when_its_last_holder_drops() {
    const HOLDERS: usize = 40;
    let mut pool = KvPool::<4>::new();
    let mut root = Session::empty();
    for i in 0..16u32 {
        root.append(&mut pool, i).unwrap(); // 一块，恰好满
    }
    let mut holders: Vec<Session> = (0..HOLDERS).map(|_| root.fork_prefix(&mut pool, 1).unwrap()).collect();
    assert_eq!(pool.refs(0), Ok(HOLDERS + 1));
    assert_eq!(pool.live_blocks(), 1, "物理恒一份");
    // 乱序回收：每回收一份引用计数恰减一，最后一份之前块不回空闲表。
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut remaining = HOLDERS + 1;
    while !holders.is_empty() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let mut h = holders.swap_remove((state % holders.len() as u64) as usize);
        h.drop_by(&mut pool).unwrap();
        remaining -= 1;
        assert_eq!(pool.refs(0), Ok(remaining));
        assert_eq!(pool.live_blocks(), 1);
    }
    root.drop_by(&mut pool).unwrap();
    assert_eq!(pool.refs(0), Err(PoolError::BadBlock), "最后一份放掉，块回空闲表");
    assert_eq!(pool.live_blocks(), 0);
}

#[test]
fn freed_holes_are_refilled_without_touching_the_survivors() {
    let mut pool = KvPool::<6>::new();
    let mut owners: Vec<Session> = Vec::new();
    for k in 0..6u32 {
        let mut s = Session::empty();
        s.append(&mut pool, 100 + k).unwrap(); // 每会话一块，占满池
        owners.push(s);
    }
    assert_eq!(pool.live_blocks(), 6);
    let mut extra = Session::empty();
    assert_eq!(extra.append(&mut pool, 999), Err(PoolError::PoolFull));
    assert_eq!(extra.block_len(), 0, "失败的 append 不留半截");
    // 放掉 1、3、5 号会话：空闲槽位不连片——碎片。
    for k in [1usize, 3, 5] {
        owners[k].drop_by(&mut pool).unwrap();
    }
    assert_eq!(pool.live_blocks(), 3);
    for k in [0usize, 2, 4] {
        assert_eq!(pool.block_tokens(k).unwrap(), &[100 + k as u32], "幸存者 {k}");
    }
    // 新会话从最前面的空洞起用槽位（首次适应），三个空洞都被填上，幸存者的内容不动。
    let mut fresh = Session::empty();
    for i in 0..35u32 {
        fresh.append(&mut pool, i).unwrap(); // 16 + 16 + 3
    }
    assert_eq!(fresh.block_len(), 3);
    assert_eq!(pool.live_blocks(), 6);
    for k in [0usize, 2, 4] {
        assert_eq!(pool.block_tokens(k).unwrap(), &[100 + k as u32], "幸存者 {k} 的内容不动");
    }
    for hole in [1usize, 3, 5] {
        assert_eq!(pool.refs(hole), Ok(1), "空洞 {hole} 已被新会话占用");
    }
    assert_eq!(pool.block_tokens(1).unwrap().len(), 16);
    assert_eq!(pool.block_tokens(3).unwrap().len(), 16);
    assert_eq!(pool.block_tokens(5).unwrap(), &[32, 33, 34]);
    // 池又满了。
    let mut one_more = Session::empty();
    assert_eq!(one_more.append(&mut pool, 7), Err(PoolError::PoolFull));
}

#[test]
fn a_shared_tail_with_room_for_one_more_token_is_never_written_in_place() {
    let mut pool = KvPool::<8>::new();
    let mut s = Session::empty();
    for i in 0..15u32 {
        s.append(&mut pool, i).unwrap(); // 尾块 15/16
    }
    let mut f = s.fork_prefix(&mut pool, 1).unwrap();
    // 两个持有者各自想写第 16 个 token：都拒，块不动、引用计数不动。
    assert_eq!(s.append(&mut pool, 99), Err(PoolError::SharedTail));
    assert_eq!(f.append(&mut pool, 98), Err(PoolError::SharedTail));
    assert_eq!(pool.block_tokens(0).unwrap().len(), 15);
    assert_eq!(pool.refs(0), Ok(2));
    // fork 放掉之后尾块重新独占：原会话续写，写满后滚新块。
    f.drop_by(&mut pool).unwrap();
    s.append(&mut pool, 99).unwrap();
    assert_eq!(pool.block_tokens(0).unwrap(), &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 99]);
    s.append(&mut pool, 100).unwrap();
    assert_eq!(s.block_len(), 2);
    assert_eq!(pool.block_tokens(1).unwrap(), &[100]);
}

#[test]
fn a_failed_append_leaves_the_session_untouched() {
    // 会话块链满：第 1025 个 token 拒，块数与池都不动。
    let mut pool = KvPool::<SESSION_MAX_BLOCKS>::new();
    let mut s = Session::empty();
    for i in 0..(SESSION_MAX_BLOCKS * KV_TOKENS_PER_BLOCK) as u32 {
        s.append(&mut pool, i).unwrap();
    }
    assert_eq!(pool.live_blocks(), SESSION_MAX_BLOCKS);
    assert_eq!(s.append(&mut pool, 7), Err(PoolError::SessionFull));
    assert_eq!(s.block_len(), SESSION_MAX_BLOCKS);
    assert_eq!(pool.live_blocks(), SESSION_MAX_BLOCKS);
    assert_eq!(pool.block_tokens(SESSION_MAX_BLOCKS - 1).unwrap().len(), 16, "尾块没被写进第 17 个 token");
    s.drop_by(&mut pool).unwrap();
    assert_eq!(pool.live_blocks(), 0);
    // 池满：开不了新块，会话块数不动。共享不腾槽位；原会话放掉之后同一个 append 才过。
    let mut small = KvPool::<2>::new();
    let mut a = Session::empty();
    let mut b = Session::empty();
    for i in 0..32u32 {
        a.append(&mut small, i).unwrap(); // 两块，池满
    }
    assert_eq!(b.append(&mut small, 5), Err(PoolError::PoolFull));
    assert_eq!(b.block_len(), 0);
    let mut c = a.fork_prefix(&mut small, 1).unwrap();
    assert_eq!(b.append(&mut small, 5), Err(PoolError::PoolFull), "共享不腾槽位");
    a.drop_by(&mut small).unwrap();
    assert_eq!(b.append(&mut small, 5), Ok(()));
    assert_eq!(small.block_tokens(1).unwrap(), &[5], "拿到的是刚回空闲表的块 1");
    assert_eq!(small.block_tokens(0).unwrap(), &(0..16u32).collect::<Vec<_>>()[..], "c 持着的前缀不动");
    c.drop_by(&mut small).unwrap();
    b.drop_by(&mut small).unwrap();
    assert_eq!(small.live_blocks(), 0);
}

#[test]
fn forking_nothing_and_forking_everything_are_both_well_behaved() {
    let mut pool = KvPool::<4>::new();
    let mut s = Session::empty();
    for i in 0..20u32 {
        s.append(&mut pool, i).unwrap();
    }
    let mut none = s.fork_prefix(&mut pool, 0).unwrap();
    assert_eq!(none.block_len(), 0);
    assert_eq!(pool.refs(0), Ok(1));
    none.drop_by(&mut pool).unwrap();
    assert_eq!(pool.live_blocks(), 2, "空 fork 的回收不动池");
    assert_eq!(none.fork_prefix(&mut pool, 0).unwrap().block_len(), 0);
    assert_eq!(none.fork_prefix(&mut pool, 1).err(), Some(PoolError::BadPrefix));
    let mut all = s.fork_prefix(&mut pool, 2).unwrap();
    assert_eq!(all.block_len(), 2);
    assert_eq!((pool.refs(0), pool.refs(1)), (Ok(2), Ok(2)));
    // 整段共享后，两个会话都不能续写半满的尾块。
    assert_eq!(s.append(&mut pool, 50), Err(PoolError::SharedTail));
    assert_eq!(all.append(&mut pool, 51), Err(PoolError::SharedTail));
    assert_eq!(pool.block_tokens(1).unwrap(), &[16, 17, 18, 19]);
    s.drop_by(&mut pool).unwrap();
    assert_eq!((pool.refs(0), pool.refs(1)), (Ok(1), Ok(1)));
    all.drop_by(&mut pool).unwrap();
    assert_eq!(pool.live_blocks(), 0);
}

#[test]
fn a_pool_with_no_slots_refuses_every_allocation() {
    let mut pool = KvPool::<0>::new();
    let mut s = Session::empty();
    assert_eq!(s.append(&mut pool, 1), Err(PoolError::PoolFull));
    assert_eq!(s.block_len(), 0);
    assert_eq!(pool.live_blocks(), 0);
    assert_eq!(s.drop_by(&mut pool), Ok(()));
    assert_eq!(pool.refs(0), Err(PoolError::BadBlock));
}
