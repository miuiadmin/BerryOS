//! Native x86-64 UEFI entry, with a bounded read from its own boot volume.
#![no_std]
#![no_main]

#[cfg(not(all(target_arch = "x86_64", target_os = "uefi")))]
compile_error!("build berrydump-x86 with --target x86_64-unknown-uefi");

use berry_efi::{
    utf16_encode, EfiBootServices, EfiFileProtocol, EfiLoadedImageProtocol,
    EfiSimpleFileSystemProtocol, EfiStatus, EfiSystemTable, EFI_BOOT_SERVICES_SIGNATURE,
    EFI_LOADED_IMAGE_PROTOCOL_GUID, EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID, EFI_SUCCESS,
    EFI_SYSTEM_TABLE_SIGNATURE,
};
use core::{ffi::c_void, ptr};
#[cfg(not(feature = "x86-handoff"))]
use core::{mem::MaybeUninit, slice};
// The feature-specific entry does not call the diagnostic library; still
// link it to supply the existing no_std panic handler.
#[cfg(feature = "x86-handoff")]
extern crate berrydump;

const LOAD_ERROR: EfiStatus = (1 << (usize::BITS - 1)) | 1;
#[cfg(feature = "x86-handoff")]
#[path = "x86_handoff.rs"]
mod handoff;

#[cfg(not(feature = "x86-handoff"))]
const PROOF: &[u8] = b"BerryOS x86 EFI volume v1\n";

type Result<T> = core::result::Result<T, EfiStatus>;

fn status(code: EfiStatus) -> Result<()> {
    if code == EFI_SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

/// The firmware provides the protocol pointers; only the two acquired file
/// handles need closing. The inspected volume is the image's own DeviceHandle.
unsafe fn with_root<T>(
    bs: &EfiBootServices,
    image: *mut c_void,
    run: impl FnOnce(*mut EfiFileProtocol) -> Result<T>,
) -> Result<T> {
    let mut loaded = ptr::null_mut();
    status((bs.handle_protocol)(
        image,
        &mut { EFI_LOADED_IMAGE_PROTOCOL_GUID },
        &mut loaded,
    ))?;
    let loaded = loaded
        .cast::<EfiLoadedImageProtocol>()
        .as_ref()
        .ok_or(LOAD_ERROR)?;
    if loaded.device_handle.is_null() {
        return Err(LOAD_ERROR);
    }
    let mut fs = ptr::null_mut();
    status((bs.handle_protocol)(
        loaded.device_handle,
        &mut { EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID },
        &mut fs,
    ))?;
    let fs = fs.cast::<EfiSimpleFileSystemProtocol>();
    let open_volume = fs.as_ref().ok_or(LOAD_ERROR)?.open_volume;
    let mut root = ptr::null_mut();
    status(open_volume(fs, &mut root))?;
    let root_proto = root.as_ref().ok_or(LOAD_ERROR)?;
    let close = root_proto.close;
    let result = run(root);
    let closed = status(close(root));
    result.and_then(|value| closed.map(|()| value))
}

#[cfg(not(feature = "x86-handoff"))]
unsafe fn probe_files(bs: &EfiBootServices, root: *mut EfiFileProtocol) -> Result<()> {
    let mut proof = [0; PROOF.len() + 1];
    let n = open_and_read(root, "\\VOLPROOF.TXT", &mut proof)?;
    if &proof[..n] != PROOF {
        return Err(LOAD_ERROR);
    }
    let mut elf = [0; 0x221];
    let n = open_and_read(root, "\\STAGE.ELF", &mut elf)?;
    if n != 0x220 {
        return Err(LOAD_ERROR);
    }
    stage_and_release(bs, &elf[..n])
}

unsafe fn open_and_read(
    root: *mut EfiFileProtocol,
    name: &str,
    buffer: &mut [u8],
) -> Result<usize> {
    let mut path = [0; 16];
    utf16_encode(name, &mut path);
    let mut file = ptr::null_mut();
    status(((*root).open)(root, &mut file, path.as_ptr(), 1, 0))?;
    let proto = file.as_ref().ok_or(LOAD_ERROR)?;
    let (read, close) = (proto.read, proto.close);
    let result = (|| {
        let mut used = 0;
        loop {
            let remaining = buffer.len() - used;
            let mut n = remaining;
            status(read(file, &mut n, buffer[used..].as_mut_ptr().cast()))?;
            if n == 0 {
                return Ok(used);
            }
            if n >= remaining {
                return Err(LOAD_ERROR);
            }
            used += n;
        }
    })();
    let closed = status(close(file));
    result.and_then(|n| closed.map(|()| n))
}

#[cfg(not(feature = "x86-handoff"))]
unsafe fn stage_and_release(bs: &EfiBootServices, elf: &[u8]) -> Result<()> {
    // Diagnostic contract, not a platform memory map. Never enter the fixture.
    const BASE: u64 = 0x0200_0000;
    const SIZE: usize = 0x2000;
    const ENTRY: u64 = BASE + 1;
    const PAGES: usize = SIZE / 4096;
    let plan = berry_loader::boot_parse_x86_efi(elf, BASE, BASE + SIZE as u64, ENTRY)
        .map_err(|_| LOAD_ERROR)?;
    if plan.span() != Some((BASE, BASE + SIZE as u64)) || bs.free_pages.is_null() {
        return Err(LOAD_ERROR);
    }
    let free: unsafe extern "efiapi" fn(u64, usize) -> EfiStatus =
        core::mem::transmute(bs.free_pages);
    let mut address = BASE;
    status((bs.allocate_pages)(2, 2, PAGES, &mut address))?; // AllocateAddress, EfiLoaderData
    let result = if address != BASE {
        Err(LOAD_ERROR)
    } else {
        // SAFETY: successful exact-address allocation exclusively owns these
        // pages until FreePages. The pages may initially be uninitialized.
        let output = slice::from_raw_parts_mut(address as *mut MaybeUninit<u8>, SIZE);
        berry_loader::boot_stage_x86_efi(elf, BASE, output, ENTRY)
            .map_err(|_| LOAD_ERROR)
            .and_then(|_| {
                // The staging API initializes the entire window on success.
                let bytes = slice::from_raw_parts(address as *const u8, SIZE);
                if &bytes[..4] == b"TEXT"
                    && &bytes[0x1000..0x1004] == b"DATA"
                    && bytes[4..0x1000]
                        .iter()
                        .chain(&bytes[0x1004..])
                        .all(|b| *b == 0)
                {
                    Ok(())
                } else {
                    Err(LOAD_ERROR)
                }
            })
    };
    result.and(status(free(address, PAGES)))
}

#[no_mangle]
pub extern "efiapi" fn efi_main(
    image: *mut c_void,
    system_table: *mut EfiSystemTable,
) -> EfiStatus {
    // SAFETY: UEFI supplies the image handle and system table at its entry.
    unsafe {
        let Some(st) = system_table.as_ref() else {
            return LOAD_ERROR;
        };
        if image.is_null() || st.hdr.signature != EFI_SYSTEM_TABLE_SIGNATURE {
            return LOAD_ERROR;
        }
        let Some(bs) = st.boot_services.as_ref() else {
            return LOAD_ERROR;
        };
        if bs.hdr.signature != EFI_BOOT_SERVICES_SIGNATURE {
            return LOAD_ERROR;
        }
        let Some(_console) = st.con_out.as_ref() else {
            return LOAD_ERROR;
        };
        #[cfg(feature = "x86-handoff")]
        return handoff::run(image, st.con_out, bs);
        #[cfg(not(feature = "x86-handoff"))]
        {
            let result = with_root(bs, image, |root| probe_files(bs, root));
            let mut message = [0; 80];
            utf16_encode(
                if result.is_ok() {
                    "X86 EFI volume read ok\r\nX86 EFI ELF staged and released\r\n"
                } else {
                    "X86 EFI boot probe failed\r\n"
                },
                &mut message,
            );
            let output = (_console.output_string)(st.con_out, message.as_ptr());
            match result.and(status(output)) {
                Ok(()) => berrydump::efi_main(image, system_table),
                Err(code) => code,
            }
        }
    }
}
