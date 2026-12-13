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

const LOAD_ERROR: EfiStatus = (1 << (usize::BITS - 1)) | 1;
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
unsafe fn probe_volume(bs: &EfiBootServices, image: *mut c_void) -> Result<()> {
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
    let (open, close) = (root_proto.open, root_proto.close);
    let mut path = [0; 16];
    utf16_encode("\\VOLPROOF.TXT", &mut path);
    let mut file = ptr::null_mut();
    let result =
        status(open(root, &mut file, path.as_ptr(), 1, 0)).and_then(|()| probe_open_file(file));
    result.and(status(close(root)))
}

unsafe fn probe_open_file(file: *mut EfiFileProtocol) -> Result<()> {
    let proto = file.as_ref().ok_or(LOAD_ERROR)?;
    let (read, close) = (proto.read, proto.close);
    let result = read_proof(file, read);
    result.and(status(close(file)))
}

unsafe fn read_proof(
    file: *mut EfiFileProtocol,
    read: unsafe extern "efiapi" fn(*mut EfiFileProtocol, *mut usize, *mut c_void) -> EfiStatus,
) -> Result<()> {
    // One extra byte distinguishes exact input from a valid prefix. Each
    // successful non-EOF iteration consumes at least one byte of this buffer.
    let mut bytes = [0u8; PROOF.len() + 1];
    let mut used = 0;
    loop {
        let remaining = bytes.len() - used;
        let mut n = remaining;
        status(read(file, &mut n, bytes[used..].as_mut_ptr().cast()))?;
        if n == 0 {
            return if &bytes[..used] == PROOF {
                Ok(())
            } else {
                Err(LOAD_ERROR)
            };
        }
        if n >= remaining {
            return Err(LOAD_ERROR);
        }
        used += n;
    }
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
        let Some(console) = st.con_out.as_ref() else {
            return LOAD_ERROR;
        };
        let result = probe_volume(bs, image);
        let mut message = [0; 48];
        utf16_encode(
            if result.is_ok() {
                "X86 EFI volume read ok\r\n"
            } else {
                "X86 EFI volume read failed\r\n"
            },
            &mut message,
        );
        let output = (console.output_string)(st.con_out, message.as_ptr());
        match result.and(status(output)) {
            Ok(()) => berrydump::efi_main(image, system_table),
            Err(code) => code,
        }
    }
}
