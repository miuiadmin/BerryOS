//! 字形缓存：字形号、字号与子像素相位 → 8 位覆盖率蒙版。
//!
//! 键是 [`GlyphKey`]（字体、字形号、26.6 字号、四乘四的子像素相位）；值是
//! [`GlyphMask`]（几何与在存储里的位置），取条目时连蒙版字节一起借出
//! （[`GlyphCache::get`]）。
//!
//! 存储是两块定长的板（[`GlyphCache::new`] 给每板的字节数）：只在活动板上
//! 顺序分配，活动板放不下就换板——另一板上的条目整板作废（下次用到时重新
//! 光栅化）。这是确定性的代际淘汰：没有空闲表、没有碎片整理、每次插入的
//! 代价恒定，最坏驻留是一板，最好接近两板。
//!
//! 相位进键的理由：字形位置保留小数（见 [`crate::layout`]），同一个字形落在
//! 不同的子像素相位上蒙版不同；不进键就得把位置取整到整像素，字距会抖。
//! 相位的档数由调用方定（缓存只认 0 到 15 的相位号）。

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;

/// 字形缓存键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphKey {
    /// 字体号（调用方的编号）。
    pub font: u16,
    /// 字形号。
    pub gid: u32,
    /// 字号，26.6 定点（一个 em 的像素数乘 64）。
    pub size: u16,
    /// 子像素相位：横向档（0 到 3）加纵向档（0 到 3）乘 4。
    pub phase: u8,
}

/// 字形蒙版在缓存里的条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphMask {
    /// 位图宽高（像素）。
    pub w: u16,
    pub h: u16,
    /// 轮廓原点到位图左上角的偏移（像素，向下向右为正；取整像素）。
    pub left: i16,
    pub top: i16,
    /// 蒙版在存储里的起点与字节数（恰 `w·h`，行主序、步长 `w`）。
    pub off: u32,
    pub len: u32,
}

/// 缓存拒面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheError {
    /// 蒙版比一整板还大。
    TooLarge { need: usize, slab: usize },
    /// `cov.len()` 不等于 `w·h`，或几何为零。
    BadGeometry { w: u16, h: u16, got: usize },
}

/// 缓存统计（观测量，不影响行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    /// 在册条目数。
    pub entries: usize,
    /// 活动板已用的字节数。
    pub used: usize,
    /// 换板次数（每次换板作废一板条目）。
    pub evictions: u64,
}

/// 两板式字形缓存。
pub struct GlyphCache {
    slabs: [Box<[u8]>; 2],
    active: usize,
    bump: usize,
    map: BTreeMap<GlyphKey, (GlyphMask, u8)>,
    evictions: u64,
}

impl GlyphCache {
    /// 每板 `slab_bytes` 字节；零板缓存什么都存不下。
    pub fn new(slab_bytes: usize) -> GlyphCache {
        let slab = || vec![0u8; slab_bytes].into_boxed_slice();
        GlyphCache {
            slabs: [slab(), slab()],
            active: 0,
            bump: 0,
            map: BTreeMap::new(),
            evictions: 0,
        }
    }

    /// 每板的字节数。
    pub fn slab_bytes(&self) -> usize {
        self.slabs[0].len()
    }

    /// 取条目：几何与蒙版字节（行主序、步长 `w`）。借用绑在缓存上——插入
    /// 新条目可能换板作废它，所以先取后插、用完再插。
    pub fn get(&self, key: GlyphKey) -> Option<(GlyphMask, &[u8])> {
        self.map.get(&key).map(|&(m, s)| {
            let bytes = &self.slabs[s as usize][m.off as usize..(m.off + m.len) as usize];
            (m, bytes)
        })
    }

    /// 存一枚蒙版。同一个键再存即替换。追加会触发换板时，能放下新蒙版的活动板末项可原位复用。
    pub fn insert(
        &mut self,
        key: GlyphKey,
        left: i16,
        top: i16,
        w: u16,
        h: u16,
        cov: &[u8],
    ) -> Result<GlyphMask, CacheError> {
        let need = usize::from(w) * usize::from(h);
        if need == 0 || cov.len() != need {
            return Err(CacheError::BadGeometry { w, h, got: cov.len() });
        }
        let slab = self.slabs[0].len();
        if need > slab {
            return Err(CacheError::TooLarge { need, slab });
        }
        // Only look up a replacement when appending would evict a slab.
        // No later allocation can overlap the last active mask. All geometry
        // checks above have succeeded, so the write below can reuse its bytes.
        if need > slab - self.bump {
            if let Some(&(old, board)) = self.map.get(&key) {
                let start = old.off as usize;
                if board as usize == self.active && start + old.len as usize == self.bump
                    && need <= slab - start
                {
                    self.bump = start;
                }
            }
        }
        if need > slab - self.bump {
            // 换板：另一板整板作废。
            self.active ^= 1;
            self.bump = 0;
            self.evictions += 1;
            let dead = self.active;
            self.map.retain(|_, (_, s)| *s as usize != dead);
        }
        let off = self.bump;
        self.slabs[self.active][off..off + need].copy_from_slice(cov);
        self.bump = off + need;
        let mask = GlyphMask { w, h, left, top, off: off as u32, len: need as u32 };
        self.map.insert(key, (mask, self.active as u8));
        Ok(mask)
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats { entries: self.map.len(), used: self.bump, evictions: self.evictions }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(gid: u32, phase: u8) -> GlyphKey {
        GlyphKey { font: 0, gid, size: 16 * 64, phase }
    }

    fn mask(w: u16, h: u16, fill: u8) -> Vec<u8> {
        vec![fill; usize::from(w) * usize::from(h)]
    }

    // —— 存取逐字节一致；不同相位是不同条目 ——
    #[test]
    fn insert_get_roundtrip_and_phases() {
        let mut c = GlyphCache::new(1024);
        assert!(c.get(key(1, 0)).is_none());
        let m = c.insert(key(1, 0), -2, 3, 4, 5, &mask(4, 5, 0xAB)).unwrap();
        assert_eq!((m.w, m.h, m.left, m.top, m.off, m.len), (4, 5, -2, 3, 0, 20));
        let (m, bytes) = c.get(key(1, 0)).unwrap();
        assert_eq!((m.w, m.h), (4, 5));
        assert_eq!(bytes, &mask(4, 5, 0xAB)[..]);
        c.insert(key(1, 5), 0, 0, 4, 5, &mask(4, 5, 0x01)).unwrap();
        assert_eq!(c.get(key(1, 5)).unwrap().1, &mask(4, 5, 0x01)[..]);
        assert_eq!(c.get(key(1, 0)).unwrap().1, &mask(4, 5, 0xAB)[..], "别的相位不串");
        assert!(c.get(key(2, 0)).is_none());
        assert_eq!(c.stats().entries, 2);
        assert_eq!(c.stats().used, 40);
        assert_eq!(c.stats().evictions, 0);
    }

    // —— 同键再存即替换 ——
    #[test]
    fn reinsert_replaces() {
        let mut c = GlyphCache::new(1024);
        c.insert(key(7, 0), 0, 0, 2, 2, &[1, 2, 3, 4]).unwrap();
        c.insert(key(7, 0), 1, 1, 2, 2, &[9, 9, 9, 9]).unwrap();
        let (m, bytes) = c.get(key(7, 0)).unwrap();
        assert_eq!((m.left, m.top), (1, 1));
        assert_eq!(bytes, &[9, 9, 9, 9]);
        assert_eq!(c.stats().entries, 1);
        assert_eq!(c.stats().used, 8, "旧字节留在板上，随下次换板回收");
    }

    #[test]
    fn replacing_the_active_tail_can_avoid_a_slab_switch() {
        let mut c = GlyphCache::new(8);
        c.insert(key(1, 0), 0, 0, 2, 4, &[1; 8]).unwrap();
        c.insert(key(2, 0), 0, 0, 2, 2, &[2; 4]).unwrap();
        c.insert(key(3, 0), 0, 0, 2, 2, &[3; 4]).unwrap();
        assert_eq!(c.stats().evictions, 1);
        for value in 4..32 {
            let m = c.insert(key(3, 0), -2, 1, 4, 1, &[value; 4]).unwrap();
            assert_eq!((m.off, m.left, m.top, m.w, m.h), (4, -2, 1, 4, 1));
            assert_eq!(c.get(key(3, 0)).unwrap().1, &[value; 4]);
        }
        assert_eq!(c.stats(), CacheStats { entries: 3, used: 8, evictions: 1 });
        assert_eq!(c.get(key(1, 0)).unwrap().1, &[1; 8]);
        assert_eq!(c.get(key(2, 0)).unwrap().1, &[2; 4]);
        // A rejected update must not rewind the bump pointer or alter the mask.
        let before = c.stats();
        assert!(c.insert(key(3, 0), 0, 0, 4, 1, &[0; 3]).is_err());
        assert_eq!(c.stats(), before);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &[31; 4]);
        // A non-tail replacement must still rotate, not overwrite its neighbour.
        c.insert(key(2, 0), 0, 0, 2, 2, &[42; 4]).unwrap();
        assert_eq!(c.stats().evictions, 2);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &[31; 4]);
    }

    #[test]
    fn tail_can_grow_into_unused_space_or_shrink_before_an_append() {
        let mut c = GlyphCache::new(8);
        c.insert(key(1, 0), 0, 0, 1, 3, &[1; 3]).unwrap();
        c.insert(key(2, 0), 0, 0, 1, 3, &[2; 3]).unwrap();
        c.insert(key(2, 0), 0, 0, 1, 5, &[3; 5]).unwrap();
        assert_eq!(c.stats().used, 8);
        c.insert(key(2, 0), 0, 0, 1, 2, &[4; 2]).unwrap();
        assert_eq!(c.stats().used, 5);
        c.insert(key(3, 0), 0, 0, 1, 3, &[5; 3]).unwrap();
        assert_eq!(c.stats().evictions, 0);
        assert_eq!(c.get(key(1, 0)).unwrap().1, &[1; 3]);
        assert_eq!(c.get(key(2, 0)).unwrap().1, &[4; 2]);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &[5; 3]);
        // Even reclaiming the tail is insufficient here.
        c.insert(key(3, 0), 0, 0, 1, 4, &[6; 4]).unwrap();
        assert_eq!(c.stats().evictions, 1);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &[6; 4]);
    }

    #[test]
    fn a_matching_offset_on_the_inactive_slab_is_not_reusable() {
        let mut c = GlyphCache::new(8);
        for gid in 1..=2 {
            c.insert(key(gid, 0), 0, 0, 2, 4, &[gid as u8; 8]).unwrap();
        }
        c.insert(key(1, 0), 0, 0, 2, 4, &[3; 8]).unwrap();
        assert_eq!(c.stats().evictions, 2);
        assert_eq!(c.get(key(2, 0)).unwrap().1, &[2; 8]);
        assert_eq!(c.get(key(1, 0)).unwrap().1, &[3; 8]);
    }

    // —— 换板：活动板放不下就换板，换到的那块板上原有的条目整板作废 ——
    #[test]
    fn slab_switch_invalidates_entries_on_the_boarded_slab() {
        let mut c = GlyphCache::new(100);
        c.insert(key(1, 0), 0, 0, 5, 8, &mask(5, 8, 1)).unwrap(); // 40 字节，板 0
        c.insert(key(2, 0), 0, 0, 5, 8, &mask(5, 8, 2)).unwrap(); // 40 字节，板 0 用了 80
        c.insert(key(3, 0), 0, 0, 5, 8, &mask(5, 8, 3)).unwrap(); // 放不下 → 换到板 1
        assert_eq!(c.stats(), CacheStats { entries: 3, used: 40, evictions: 1 });
        // 板 0 上的条目仍然可取（两板都有效，蒙版各在各的板上）。
        assert_eq!(c.get(key(1, 0)).unwrap().1, &mask(5, 8, 1)[..]);
        assert_eq!(c.get(key(2, 0)).unwrap().1, &mask(5, 8, 2)[..]);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &mask(5, 8, 3)[..]);
        c.insert(key(4, 0), 0, 0, 5, 8, &mask(5, 8, 4)).unwrap(); // 板 1 用了 80
        c.insert(key(5, 0), 0, 0, 5, 8, &mask(5, 8, 5)).unwrap(); // 再换回板 0：板 0 上的 1、2 作废
        assert_eq!(c.stats(), CacheStats { entries: 3, used: 40, evictions: 2 });
        assert!(c.get(key(1, 0)).is_none() && c.get(key(2, 0)).is_none());
        assert_eq!(c.get(key(5, 0)).unwrap().1, &mask(5, 8, 5)[..]);
        assert_eq!(c.get(key(3, 0)).unwrap().1, &mask(5, 8, 3)[..], "板 1 的条目不受影响");
        assert_eq!(c.get(key(4, 0)).unwrap().1, &mask(5, 8, 4)[..]);
    }

    // —— 恰好填满与差一字节 ——
    #[test]
    fn exact_fit_and_one_byte_over() {
        let mut c = GlyphCache::new(64);
        c.insert(key(1, 0), 0, 0, 8, 8, &mask(8, 8, 1)).unwrap();
        assert_eq!(c.stats().used, 64);
        c.insert(key(2, 0), 0, 0, 1, 1, &[7]).unwrap();
        assert_eq!(c.stats().evictions, 1, "差一字节也得换板");
        assert_eq!(c.get(key(2, 0)).unwrap().1, &[7]);
    }

    // —— 拒面：比板大、长度不符、零几何、零板 ——
    #[test]
    fn rejects_bad_inserts() {
        let mut c = GlyphCache::new(16);
        assert_eq!(
            c.insert(key(1, 0), 0, 0, 5, 5, &mask(5, 5, 0)),
            Err(CacheError::TooLarge { need: 25, slab: 16 })
        );
        assert_eq!(
            c.insert(key(1, 0), 0, 0, 4, 4, &[0; 15]),
            Err(CacheError::BadGeometry { w: 4, h: 4, got: 15 })
        );
        assert_eq!(
            c.insert(key(1, 0), 0, 0, 0, 4, &[]),
            Err(CacheError::BadGeometry { w: 0, h: 4, got: 0 })
        );
        assert_eq!(
            c.insert(key(1, 0), 0, 0, u16::MAX, u16::MAX, &[]),
            Err(CacheError::BadGeometry { w: u16::MAX, h: u16::MAX, got: 0 })
        );
        assert!(c.get(key(1, 0)).is_none());
        assert_eq!(c.stats().entries, 0, "拒面零落笔");
        assert!(c.stats().evictions == 0);
        let mut z = GlyphCache::new(0);
        assert_eq!(z.insert(key(1, 0), 0, 0, 1, 1, &[1]), Err(CacheError::TooLarge { need: 1, slab: 0 }));
        assert!(z.get(key(1, 0)).is_none());
    }

    // —— 键的次序确定：字体、字形号、字号、相位依次比较 ——
    #[test]
    fn keys_order_deterministically() {
        let k = |font, gid, size, phase| GlyphKey { font, gid, size, phase };
        let mut v = vec![k(0, 2, 64, 0), k(1, 1, 64, 0), k(0, 1, 128, 0), k(0, 1, 64, 3), k(0, 1, 64, 0)];
        v.sort();
        assert_eq!(v, vec![k(0, 1, 64, 0), k(0, 1, 64, 3), k(0, 1, 128, 0), k(0, 2, 64, 0), k(1, 1, 64, 0)]);
    }
}
