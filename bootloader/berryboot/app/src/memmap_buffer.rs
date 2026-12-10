//! 终图缓冲的分配、扩容与重取；地址必须能由交接后的内核直读。

use berry_efi::{
    EfiMemoryDescriptor, EfiStatus, EFI_BUFFER_TOO_SMALL, EFI_LOADER_DATA, EFI_SUCCESS,
};
use core::mem::{align_of, size_of};

use crate::{efi_ext::EFI_ALLOCATE_MAX_ADDRESS, DRAM_BASE, DRAM_WINDOW_MAX};

const PAGE: usize = 4096;
// 与接收端 berry_mm::memmap::EFI_DESC_VERSION 同口径。
const DESC_VERSION: u32 = 1;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    Allocate(EfiStatus),
    Free(EfiStatus),
    Get(EfiStatus),
    TooSmall(usize),
    InvalidLayout,
}

/// UEFI 的原始出参。在校验之前不走查描述符、不写入 handoff。
pub(super) struct RawMap {
    pub size: usize,
    pub key: usize,
    pub stride: usize,
    pub version: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub size: u32,
    pub key: usize,
    pub stride: u32,
    pub version: u32,
}

#[derive(Debug)]
pub(super) struct Buffer {
    pa: u64,
    pages: usize,
}

impl Buffer {
    pub(super) fn pa(&self) -> u64 {
        self.pa
    }

    fn capacity(&self) -> usize {
        self.pages * PAGE
    }

    fn allocate(
        bytes: usize,
        allocate: &mut impl FnMut(u32, usize, usize, &mut u64) -> EfiStatus,
        free: &mut impl FnMut(u64, usize) -> EfiStatus,
    ) -> Result<Self, Error> {
        if bytes == 0 || bytes > (DRAM_WINDOW_MAX - DRAM_BASE) as usize {
            return Err(Error::InvalidLayout);
        }
        let pages = bytes.div_ceil(PAGE);
        // AllocateMaxAddress 的输入为包含式最大地址；内核窗口上界不包含。
        let mut pa = DRAM_WINDOW_MAX - 1;
        let status = allocate(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA, pages, &mut pa);
        if status != EFI_SUCCESS {
            return Err(Error::Allocate(status));
        }
        let buf = Self { pa, pages };
        let end = pa.checked_add(buf.capacity() as u64);
        if pa < DRAM_BASE || pa % PAGE as u64 != 0 || end.is_none_or(|n| n > DRAM_WINDOW_MAX) {
            buf.release(free)?;
            return Err(Error::InvalidLayout);
        }
        Ok(buf)
    }

    fn release(self, free: &mut impl FnMut(u64, usize) -> EfiStatus) -> Result<(), Error> {
        let status = free(self.pa, self.pages);
        if status != EFI_SUCCESS {
            return Err(Error::Free(status));
        }
        Ok(())
    }

    /// 复用整个缓冲。可在首次 EBS 失败后调用，不分配、不释放。
    pub(super) fn read(
        &self,
        get: &mut impl FnMut(&mut RawMap, *mut EfiMemoryDescriptor) -> EfiStatus,
    ) -> Result<Snapshot, Error> {
        let capacity = self.capacity();
        let mut raw = RawMap {
            size: capacity,
            key: 0,
            stride: 0,
            version: 0,
        };
        let status = get(&mut raw, self.pa as *mut EfiMemoryDescriptor);
        if status == EFI_BUFFER_TOO_SMALL && raw.size > capacity {
            return Err(Error::TooSmall(raw.size));
        }
        if status != EFI_SUCCESS {
            return Err(Error::Get(status));
        }
        if raw.size == 0
            || raw.size > capacity
            || raw.stride < size_of::<EfiMemoryDescriptor>()
            || raw.stride % align_of::<EfiMemoryDescriptor>() != 0
            || raw.size % raw.stride != 0
            || raw.version != DESC_VERSION
        {
            return Err(Error::InvalidLayout);
        }
        // 窗口容量不超过 1 GiB；非零且整除保证 stride <= size。
        Ok(Snapshot {
            size: raw.size as u32,
            key: raw.key,
            stride: raw.stride as u32,
            version: raw.version,
        })
    }
}

/// 在任何 EBS 调用前抓终图。最多扩容一次；成功的页保留到内核接管。
pub(super) fn capture(
    mut allocate: impl FnMut(u32, usize, usize, &mut u64) -> EfiStatus,
    mut free: impl FnMut(u64, usize) -> EfiStatus,
    get: &mut impl FnMut(&mut RawMap, *mut EfiMemoryDescriptor) -> EfiStatus,
) -> Result<(Buffer, Snapshot), Error> {
    let mut request = PAGE;
    loop {
        let buf = Buffer::allocate(request, &mut allocate, &mut free)?;
        let err = match buf.read(get) {
            Ok(map) => return Ok((buf, map)),
            Err(err) => err,
        };
        buf.release(&mut free)?;
        if let Error::TooSmall(required) = err {
            if request == PAGE {
                // 释放/分配本身会改变图；多留一页，并按真实页容量重取。
                request = required.checked_add(PAGE).ok_or(Error::InvalidLayout)?;
                continue;
            }
        }
        return Err(err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn grow_on_firmware_status_and_reuse_same_buffer() {
        const REAL_TOO_SMALL: usize = (1 << (usize::BITS - 1)) | 5;
        const USED: usize = 86 * 48; // 比首个 4 KiB 缓冲大，含正常的 48 B 描述符步长。
        let trace = RefCell::new(Vec::new());
        let mut reads = 0;
        let mut get = |raw: &mut RawMap, pa: *mut EfiMemoryDescriptor| {
            reads += 1;
            trace.borrow_mut().push(("get", pa as u64, raw.size));
            raw.size = USED;
            if reads == 1 {
                return REAL_TOO_SMALL;
            }
            raw.key = 100 + reads;
            raw.stride = 48;
            raw.version = 1;
            EFI_SUCCESS
        };
        let (buf, first) = capture(
            |kind, typ, pages, pa| {
                assert_eq!((kind, typ, *pa), (1, EFI_LOADER_DATA, DRAM_WINDOW_MAX - 1));
                *pa = DRAM_WINDOW_MAX - (pages * PAGE) as u64;
                trace.borrow_mut().push(("alloc", *pa, pages));
                EFI_SUCCESS
            },
            |pa, pages| {
                trace.borrow_mut().push(("free", pa, pages));
                EFI_SUCCESS
            },
            &mut get,
        )
        .unwrap();
        assert_eq!(
            first,
            Snapshot {
                size: USED as u32,
                key: 102,
                stride: 48,
                version: 1
            }
        );
        let retry = buf.read(&mut get).unwrap();
        assert_eq!(retry.key, 103);
        assert_eq!(retry.size, first.size);
        let first_pa = DRAM_WINDOW_MAX - PAGE as u64;
        let grown_pa = DRAM_WINDOW_MAX - (3 * PAGE) as u64;
        assert_eq!(
            *trace.borrow(),
            [
                ("alloc", first_pa, 1),
                ("get", first_pa, PAGE),
                ("free", first_pa, 1),
                ("alloc", grown_pa, 3),
                ("get", grown_pa, 3 * PAGE),
                ("get", grown_pa, 3 * PAGE),
            ]
        );
    }

    #[test]
    fn refuses_buffers_outside_the_half_open_window() {
        let mut released = Vec::new();
        for returned in [
            DRAM_BASE - PAGE as u64,
            DRAM_BASE + 1,
            DRAM_WINDOW_MAX,
            u64::MAX - 4095,
        ] {
            let result = Buffer::allocate(
                PAGE,
                &mut |_, _, _, pa| {
                    *pa = returned;
                    EFI_SUCCESS
                },
                &mut |pa, pages| {
                    released.push((pa, pages));
                    EFI_SUCCESS
                },
            );
            assert_eq!(result.unwrap_err(), Error::InvalidLayout);
            assert_eq!(released.pop(), Some((returned, 1)));
            assert!(released.is_empty());
        }
        // 首地址在窗内不够：整段缓冲都必须在窗内。
        let pa_crosses_top = DRAM_WINDOW_MAX - PAGE as u64;
        let result = Buffer::allocate(
            2 * PAGE,
            &mut |_, _, _, pa| {
                *pa = pa_crosses_top;
                EFI_SUCCESS
            },
            &mut |pa, pages| {
                released.push((pa, pages));
                EFI_SUCCESS
            },
        );
        assert_eq!(result.unwrap_err(), Error::InvalidLayout);
        assert_eq!(released, [(pa_crosses_top, 2)]);
        let mut no_free = |_, _| panic!("没有得到页，不得释放");
        assert_eq!(
            Buffer::allocate(
                usize::MAX,
                &mut |_, _, _, _| panic!("不请求超窗缓冲"),
                &mut no_free
            )
            .unwrap_err(),
            Error::InvalidLayout
        );
        const OUT_OF_RESOURCES: usize = (1 << (usize::BITS - 1)) | 9;
        assert_eq!(
            Buffer::allocate(PAGE, &mut |_, _, _, _| OUT_OF_RESOURCES, &mut no_free).unwrap_err(),
            Error::Allocate(OUT_OF_RESOURCES)
        );
    }

    #[test]
    fn rejects_invalid_map_shapes_and_limits_growth() {
        let buf = Buffer {
            pa: DRAM_BASE,
            pages: 1,
        };
        for (size, stride, version) in [
            (0, 48, 1),
            (PAGE + 8, 48, 1),
            (49, 48, 1),
            (82, 41, 1),
            (32, 32, 1),
            (48, 48, 0),
        ] {
            let result = buf.read(&mut |raw, _| {
                (raw.size, raw.stride, raw.version) = (size, stride, version);
                EFI_SUCCESS
            });
            assert_eq!(result, Err(Error::InvalidLayout));
        }
        let mut read_count = 0;
        let mut free_count = 0;
        let result = capture(
            |_, _, _, pa| {
                *pa = DRAM_BASE;
                EFI_SUCCESS
            },
            |_, _| {
                free_count += 1;
                EFI_SUCCESS
            },
            &mut |raw, _| {
                read_count += 1;
                raw.size += 48;
                EFI_BUFFER_TOO_SMALL
            },
        );
        assert!(matches!(result, Err(Error::TooSmall(_))));
        assert_eq!((read_count, free_count), (2, 2));
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：缓冲长度与出参界都含等号。期望值手算。----

    /// 缓冲长度的窗：下界闭、上界开——恰一整窗（1 GiB = 262144 页）合法，多一字节连请求都不发。
    #[test]
    fn buffer_size_may_fill_the_whole_window_but_not_one_byte_more() {
        const WINDOW: usize = (DRAM_WINDOW_MAX - DRAM_BASE) as usize;
        assert_eq!((WINDOW, WINDOW / PAGE), (1 << 30, 262_144));
        let buf = Buffer::allocate(
            WINDOW,
            &mut |_, _, pages, pa| {
                assert_eq!(pages, 262_144);
                *pa = DRAM_BASE;
                EFI_SUCCESS
            },
            &mut |_, _| panic!("合法缓冲不得释放"),
        )
        .unwrap();
        assert_eq!((buf.pa(), buf.pages), (DRAM_BASE, 262_144));
        // 多一字节：不向固件要就拒（上面 usize::MAX 那一例钉不住「窗长 + 1」）。
        let mut asked = false;
        let err = Buffer::allocate(
            WINDOW + 1,
            &mut |_, _, _, _| {
                asked = true;
                EFI_SUCCESS
            },
            &mut |_, _| panic!("没有得到页，不得释放"),
        )
        .unwrap_err();
        assert_eq!((err, asked), (Error::InvalidLayout, false));
    }

    /// 出参恰等容量时按固件给的状态判：报「太小」就是取图失败（没多要一字节，不是要扩容），
    /// 报成功且步长整除容量就是合法图；步长恰等描述符大小（40 字节）也合法。
    #[test]
    fn map_outputs_at_exact_capacity_are_judged_by_the_status() {
        assert_eq!(size_of::<EfiMemoryDescriptor>(), 40);
        let buf = Buffer { pa: DRAM_BASE, pages: 1 };
        let too_small = buf.read(&mut |raw, _| {
            (raw.size, raw.stride, raw.version) = (PAGE, 64, 1);
            EFI_BUFFER_TOO_SMALL
        });
        assert_eq!(too_small, Err(Error::Get(EFI_BUFFER_TOO_SMALL)));
        let ok = buf.read(&mut |raw, _| {
            (raw.size, raw.key, raw.stride, raw.version) = (PAGE, 7, 64, 1);
            EFI_SUCCESS
        });
        assert_eq!(ok, Ok(Snapshot { size: PAGE as u32, key: 7, stride: 64, version: 1 }));
        let exact_stride = buf.read(&mut |raw, _| {
            (raw.size, raw.key, raw.stride, raw.version) = (80, 9, 40, 1);
            EFI_SUCCESS
        });
        assert_eq!(exact_stride, Ok(Snapshot { size: 80, key: 9, stride: 40, version: 1 }));
        // 步长比描述符小（32，仍是 8 的倍数）：装不下一条描述符，畸形。
        let short_stride = buf.read(&mut |raw, _| {
            (raw.size, raw.stride, raw.version) = (64, 32, 1);
            EFI_SUCCESS
        });
        assert_eq!(short_stride, Err(Error::InvalidLayout));
    }
}
