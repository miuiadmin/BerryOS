//! Native x86-64 UEFI entry for the existing read-only device inventory.
#![no_std]
#![no_main]

#[cfg(not(all(target_arch = "x86_64", target_os = "uefi")))]
compile_error!("build berrydump-x86 with --target x86_64-unknown-uefi");

use berry_efi::{EfiStatus, EfiSystemTable};
use core::ffi::c_void;

#[no_mangle]
pub extern "efiapi" fn efi_main(
    image: *mut c_void,
    system_table: *mut EfiSystemTable,
) -> EfiStatus {
    berrydump::efi_main(image, system_table)
}
