/* P7-x0 x86_64 最小集引导链接脚本（ADR #41 范围盒子）。
 *
 * 布局：链接基址 0x4000000（64MiB；VMA==PMA 恒等——PVH 入口期分页关闭，
 * 物理=线性）。首 1GiB 由 boot32 弹床以 512 × 2MiB 大页恒等映射（qemu64
 * 默认 CPU 不广播 1GiB 页，2MiB 是可移植面）。
 *
 * 几何裁决（2026-12-25）：低内存 [2,8) MiB 是父 Shell 窗、[8,40) MiB 是清单
 * 命令子窗（l2 槽 1..=3 / 4+4i），内核原驻 [1,2) MiB 只剩 360B 余量；内核
 * 上移到 64MiB，独占 [64,68) MiB（跨度门 4MiB，tools/verify-product-image.py），
 * 与用户窗/子窗/归档（自顶向下分配）互不相交。
 *
 * 两条纪律：
 *  - .note 绝不 DISCARD（用户态 link-user.ld 的 `*(.note*)` 弃单在这里是
 *    大忌）：PVH 引导协议靠 ELF note `Xen`/type 18（XEN_ELFNOTE_PHYS32_ENTRY）
 *    向 QEMU 主侧声明 32 位入口，丢 note = QEMU 按 bzImage 面拒收 ELF64。
 *  - .note 单列 PT_NOTE 段（QEMU 扫 program header 面不扫 section 表）。
 */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS {
    text   PT_LOAD  FLAGS(5); /* R-X */
    rodata PT_LOAD  FLAGS(4); /* R-- */
    note   PT_NOTE  FLAGS(4); /* R--：PVH Xen note */
    efi    PT_NOTE  FLAGS(4); /* R--：独立 Berry EFI64 note */
    data   PT_LOAD  FLAGS(6); /* RW- */
}

SECTIONS {
    . = 0x4000000;

    /* boot32 弹床置首（PVH 32 位入口；顺序非协议要求，集中可读性）。 */
    .text : {
        KEEP(*(.text.boot))
        *(.text .text.*)
    } :text

    /* Keep the entire pinned copy in the existing RX LOAD, in the same order
     * as link-probe-user.ld, including the Rust callee and any alignment gap. */
    .usrprog : ALIGN(16) {
        KEEP(*(.usrprog))
        KEEP(*(.usrprog.check))
        . = ALIGN(8);
        KEEP(*(.usrprog.pin))
        user_prog_end = .;
    } :text =0
    /DISCARD/ : { *(.tdata.probe) *(.tbss.probe) }
    ASSERT(user_prog_start == ADDR(.usrprog) && probe_check >= user_prog_start &&
           probe_check < user_prog_end, "incomplete pinned x86 user probe")

    . = ALIGN(0x1000);
    .rodata : ALIGN(4) {
        *(.rodata .rodata.*)
        *(.srodata .srodata.*)
    } :rodata

    .note.berry.efi64 : ALIGN(4) {
        KEEP(*(.note.berry.efi64))
    } :efi

    .note : ALIGN(4) {
        *(.note .note.*)
    } :note

    . = ALIGN(0x1000);
    .data : ALIGN(16) {
        *(.data .data.*)
        *(.sdata .sdata.*)
        /* The GOT is file-backed data and must precede .bss. As an orphan it
         * landed after .bss inside the same RW PT_LOAD, so the file carried the
         * whole .bss range as zero padding (2,097,920 B on main 76d0044f8, over
         * the 2 MiB EFI scratch cap; slice 4.13 moves it back: the memory image
         * is unchanged except these 32 B and the file drops the .bss span). */
        *(.got .got.*)
    } :data

    .bss (NOLOAD) : ALIGN(16) {
        __bss_start = .;
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } :data

    __kernel_end = .;

    /DISCARD/ : {
        *(.comment)
        *(.eh_frame*)
        /* 无 .note*——见文件头纪律 */
    }
}
