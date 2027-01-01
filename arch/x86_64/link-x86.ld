/* P7-x0 x86_64 最小集引导链接脚本（ADR #41 范围盒子）。
 *
 * 布局：链接基址 0x02000000（32MiB，避开用户窗口；VMA==PMA 恒等——
 * PVH 入口期分页关闭，物理=线性）。首 1GiB 由 boot32 弹床以 512 × 2MiB
 * 大页恒等映射（qemu64 默认 CPU 不广播 1GiB 页，2MiB 是可移植面）。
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
    /* 固定用户窗为 2..8 MiB，三个子映像最末到 30 MiB。
     * 内核所有 LOAD（包括 NOLOAD 堆）必须在用户映射之外。 */
    . = 0x02000000;
    __kernel_start = .;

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
        /* 若 GOT 作为 orphan 落在 .bss 后，整个零填充堆与调度表计入 p_filesz。 */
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
    ASSERT(ADDR(.usrprog) + SIZEOF(.usrprog) <= 0x02100000, "x86 text exceeds IRQ frame range")
    ASSERT(__kernel_start >= 0x02000000 && __kernel_end <= 0x04000000,
           "x86 kernel crosses reserved user or staging windows")

    /DISCARD/ : {
        *(.comment)
        *(.eh_frame*)
        /* 无 .note*——见文件头纪律 */
    }
}
