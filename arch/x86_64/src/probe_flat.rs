//! Independent flat binary build of the fixed x86 EFI userspace diagnostic.
#![no_std]

core::arch::global_asm!(include_str!("user_roundtrip.S"), options(att_syntax));
