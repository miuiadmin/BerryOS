//! One-shot OVMF handoff to the real x86 kernel's diagnostic entry.
//! Inherited firmware mapping is kept intact: this probe does not reclaim it.

use super::{open_and_read, status, with_root, Result, LOAD_ERROR};
use berry_efi::{
    utf16_encode, EfiBootServices, EfiMemoryDescriptor, EfiSimpleTextOutputProtocol, EfiStatus,
};
use core::{arch::asm, ffi::c_void, mem::MaybeUninit, ptr, slice};

const PAGE: usize = 4096;
// KERNEL.ELF is read whole before staging; 2 MiB leaves headroom over the
// bsh-session kernel (~1.03 MiB with the archive view). tools/verify-product-image.py
// enforces the same cap on the product side so an unbootable disk never ships.
const SCRATCH_SIZE: usize = 2 * 1024 * 1024;
const PHYS_BASE: u64 = 0x10_0000; // lower bound of the kernel's physical span (it links at 64 MiB)
const PHYS_TOP: u64 = 0x1000_0000; // kernel ELF staging limit, not the guest RAM size
// Only the bsh kernel accepts archives throughout the first supervisor GiB.
const ARCHIVE_TOP: u64 = if cfg!(feature = "bsh-start") { 1 << 30 } else { PHYS_TOP };
const USER_BASE: u64 = 0x20_0000;
const USER_SIZE: usize = if cfg!(feature = "bsh-start") { 0x60_0000 } else { 0x20_0000 };
const INVALID_PARAMETER: EfiStatus = (1 << (usize::BITS - 1)) | 2;

type FreePages = unsafe extern "efiapi" fn(u64, usize) -> EfiStatus;
struct Image {
    base: u64,
    pages: usize,
    entry: u64,
}

unsafe fn stage(bs: &EfiBootServices, free: FreePages, elf: &[u8]) -> Result<Image> {
    let entry = berry_loader::x86_efi_note::entry_for_version(elf, 3).map_err(|_| LOAD_ERROR)?;
    let plan = berry_loader::boot_parse_x86_efi(elf, PHYS_BASE, PHYS_TOP, entry)
        .map_err(|_| LOAD_ERROR)?;
    let (first, top) = plan.span().ok_or(LOAD_ERROR)?;
    let base = first & !(PAGE as u64 - 1);
    let len = (top - base) as usize;
    let pages = len / PAGE;
    let mut address = base;
    status((bs.allocate_pages)(2, 2, pages, &mut address))?;
    let loaded = if address != base {
        false
    } else {
        let out = slice::from_raw_parts_mut(base as *mut MaybeUninit<u8>, len);
        berry_loader::boot_stage_x86_efi(elf, base, out, entry).is_ok()
            && (0..len).all(|i| {
                let offset = base + i as u64;
                let byte = plan
                    .segments()
                    .iter()
                    .find_map(|s| {
                        let rel = offset.checked_sub(s.paddr)?;
                        (rel < s.filesz).then(|| elf[(s.file_off + rel) as usize])
                    })
                    .unwrap_or(0);
                ptr::read_volatile((base as *const u8).add(i)) == byte
            })
    };
    if !loaded {
        let _ = free(address, pages);
        return Err(LOAD_ERROR);
    }
    Ok(Image { base, pages, entry })
}

unsafe fn load(image: *mut c_void, bs: &EfiBootServices) -> Result<Image> {
    if bs.free_pages.is_null() {
        return Err(LOAD_ERROR);
    }
    let free: FreePages = core::mem::transmute(bs.free_pages);
    let mut scratch = 0u64;
    status((bs.allocate_pages)(0, 2, SCRATCH_SIZE / PAGE, &mut scratch))?;
    let result = if scratch == 0 {
        Err(LOAD_ERROR)
    } else {
        let raw = scratch as *mut u8;
        ptr::write_bytes(raw, 0, SCRATCH_SIZE);
        let buffer = slice::from_raw_parts_mut(raw, SCRATCH_SIZE);
        with_root(bs, image, |root| {
            open_and_read(root, "\\KERNEL.ELF", buffer)
        })
        .and_then(|n| stage(bs, free, &buffer[..n]))
    };
    let cleanup = status(free(scratch, SCRATCH_SIZE / PAGE));
    result.and_then(|kernel| match cleanup {
        Ok(()) => Ok(kernel),
        Err(code) => {
            let _ = free(kernel.base, kernel.pages);
            Err(code)
        }
    })
}

unsafe fn reserve_user(bs: &EfiBootServices, kernel: Image) -> Result<Image> {
    // Reserve and clear the complete temporary window. Before CPL3 the kernel
    // replaces the supervisor leaves with individual approved user pages.
    let free: FreePages = core::mem::transmute(bs.free_pages);
    let mut base = USER_BASE;
    let result = status((bs.allocate_pages)(2, 2, USER_SIZE / PAGE, &mut base));
    match result {
        Ok(()) if base == USER_BASE => {
            ptr::write_bytes(base as *mut u8, 0, USER_SIZE);
            Ok(kernel)
        }
        outcome => {
            if outcome.is_ok() {
                let _ = free(base, USER_SIZE / PAGE);
            }
            let _ = free(kernel.base, kernel.pages);
            Err(outcome.err().unwrap_or(LOAD_ERROR))
        }
    }
}

unsafe fn load_rootfs(
    image: *mut c_void,
    bs: &EfiBootServices,
    kernel: Image,
) -> Result<(Image, u64, usize)> {
    // 4 MiB carries the multi-child manifest archive (bsh plus up to five
    // program ELFs of ~350 KiB each); the EOF probe page is allocated on top
    // of this. tools/verify-product-image.py enforces the same cap on ROOTFS.CPI.
    const LIMIT: usize = if cfg!(feature = "bsh-start") { 4 * 1024 * 1024 } else { 64 * 1024 };
    const PAGES: usize = LIMIT / PAGE + 1; // one extra byte for EOF detection
    let free: FreePages = core::mem::transmute(bs.free_pages);
    let mut pa = ARCHIVE_TOP - 1;
    let allocated = status((bs.allocate_pages)(1, 2, PAGES, &mut pa));
    let archive = allocated.and_then(|()| {
        let end = pa.checked_add((PAGES * PAGE) as u64).ok_or(LOAD_ERROR)?;
        if pa < PHYS_BASE
            || pa & (PAGE as u64 - 1) != 0
            || end > ARCHIVE_TOP
            || (pa < USER_BASE + USER_SIZE as u64 && USER_BASE < end)
            || (pa < kernel.base + (kernel.pages * PAGE) as u64 && kernel.base < end)
        {
            return Err(LOAD_ERROR);
        }
        let raw = pa as *mut u8;
        ptr::write_bytes(raw, 0, PAGES * PAGE);
        let buffer = slice::from_raw_parts_mut(raw, LIMIT + 1);
        let len = with_root(bs, image, |root| {
            open_and_read(root, "\\ROOTFS.CPI", buffer)
        })?;
        if len == 0 {
            return Err(LOAD_ERROR);
        }
        Ok((pa, len))
    });
    match archive {
        Ok((pa, len)) => Ok((kernel, pa, len)),
        Err(code) => {
            if allocated.is_ok() {
                let _ = free(pa, PAGES);
            }
            let _ = free(USER_BASE, USER_SIZE / PAGE);
            let _ = free(kernel.base, kernel.pages);
            Err(code)
        }
    }
}

/// Read the current mode before EBS; headless or unsupported layouts leave no window.
unsafe fn gop(bs: &EfiBootServices) -> (u64, u64, u64, u64) {
    use berry_efi::{
        EfiGraphicsOutputModeInfo, EfiGraphicsOutputProtocol, EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID,
    };
    let mut raw = ptr::null_mut();
    let mut guid = EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID;
    const ABSENT: (u64, u64, u64, u64) = (0, 0, 0, 0);
    if (bs.locate_protocol)(&mut guid, ptr::null_mut(), &mut raw) != 0 {
        return ABSENT;
    }
    let Some(protocol) = raw.cast::<EfiGraphicsOutputProtocol>().as_ref() else {
        return ABSENT;
    };
    let Some(mode) = protocol.mode.as_ref() else {
        return ABSENT;
    };
    if mode.size_of_info < core::mem::size_of::<EfiGraphicsOutputModeInfo>() {
        return ABSENT;
    }
    let Some(info) = mode.info.as_ref() else {
        return ABSENT;
    };
    let (width, height, stride) = (
        info.horizontal_resolution as u64,
        info.vertical_resolution as u64,
        info.pixels_per_scan_line as u64,
    );
    if info.pixel_format > 1
        || !(640..=4096).contains(&width)
        || !(200..=2160).contains(&height)
        || stride < width
        || stride > 4096
        || stride * height * 4 > mode.frame_buffer_size as u64
    {
        return ABSENT;
    }
    (
        mode.frame_buffer_base,
        (stride << 32) | (height << 16) | width,
        mode.frame_buffer_size as u64,
        berry_loader::x86_efi_note::GOP_FORMAT_TAG | info.pixel_format as u64,
    )
}

#[repr(align(16))]
struct Map([MaybeUninit<u8>; 32768]);

unsafe fn serial(bytes: &[u8]) {
    for byte in bytes {
        for _ in 0..65536 {
            let lsr: u8;
            asm!("in al, dx", in("dx") 0x3fdu16, out("al") lsr, options(nomem, nostack));
            if lsr & 0x20 != 0 {
                asm!("out dx, al", in("dx") 0x3f8u16, in("al") *byte, options(nomem, nostack));
                break;
            }
        }
    }
}

unsafe fn handoff(
    image: *mut c_void,
    bs: &EfiBootServices,
    entry: u64,
    rootfs: u64,
    rootfs_len: usize,
    (fb, geometry, size, format): (u64, u64, u64, u64),
) -> ! {
    let mut storage = Map([MaybeUninit::uninit(); 32768]);
    let get_map = bs.get_memory_map;
    let exit = bs.exit_boot_services;
    for _ in 0..3 {
        let mut len = storage.0.len();
        let (mut key, mut stride, mut version) = (0usize, 0usize, 0u32);
        let map = get_map(
            &mut len,
            storage.0.as_mut_ptr().cast::<EfiMemoryDescriptor>(),
            &mut key,
            &mut stride,
            &mut version,
        );
        if map != 0 || len > storage.0.len() || stride == 0 || len < stride {
            break;
        }
        // No firmware service between GetMemoryMap and ExitBootServices.
        let code = exit(image, key);
        if code == 0 {
            asm!("cli", options(nomem, nostack));
            serial(b"X86 EFI EBS ok\r\n");
            asm!("jmp {entry}", entry = in(reg) entry, in("rdi") USER_BASE,
                 in("rsi") USER_SIZE, in("rdx") rootfs, in("rcx") rootfs_len, in("r8") fb,
                 in("r9") geometry, in("r10") size, in("r11") format, options(noreturn));
        }
        if code != INVALID_PARAMETER {
            break;
        }
    }
    // Firmware may have made a partial transition after an EBS attempt. Only
    // direct serial and halt, never ConOut or a return through firmware.
    serial(b"X86 EFI handoff failed\r\n");
    loop {
        asm!("cli", "hlt", options(nomem, nostack));
    }
}

pub(super) unsafe fn run(
    image: *mut c_void,
    console: *mut EfiSimpleTextOutputProtocol,
    bs: &EfiBootServices,
) -> EfiStatus {
    let kernel = load(image, bs)
        .and_then(|kernel| reserve_user(bs, kernel))
        .and_then(|kernel| load_rootfs(image, bs, kernel));
    #[cfg(feature = "bsh-start")]
    if let Ok((_, pa, _)) = &kernel {
        if *pa >= PHYS_TOP {
            let mut line = *b"X86 EFI archive pa=00000000\r\n";
            for i in 0..8 {
                line[19+i] = b"0123456789abcdef"[((*pa >> (28 - i * 4)) & 15) as usize];
            }
            serial(&line);
        }
    }
    let mut text = [0; 64];
    utf16_encode(
        if kernel.is_ok() {
            "X86 EFI kernel staged\r\n"
        } else {
            "X86 EFI kernel load failed\r\n"
        },
        &mut text,
    );
    let _ = ((*console).output_string)(console, text.as_ptr());
    match kernel {
        Ok((k, rootfs, len)) => handoff(image, bs, k.entry, rootfs, len, gop(bs)),
        Err(code) => code,
    }
}
