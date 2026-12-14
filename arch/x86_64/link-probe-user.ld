/* Deliberately give the diagnostic user ELF a non-page-base entry. */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(user_prog_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    tls PT_TLS FLAGS(4);
}
SECTIONS {
    . = 0x200080;
    .text : {
        KEEP(*(.usrprog))
        KEEP(*(.usrprog.check))
        . = ALIGN(8);
    } :text =0
    .tdata : {
        KEEP(*(.tdata.probe))
        user_prog_end = .;
    } :text :tls
    .tbss (NOLOAD) : { KEEP(*(.tbss.probe)) } :tls
    /* TLS NOBITS alone does not enlarge the ordinary RX LOAD in LLD.
     * Reserve its virtual tail without adding bytes to the pinned file. */
    .zero_tail user_prog_end (NOLOAD) : { . += SIZEOF(.tbss); } :text
    ASSERT(SIZEOF(.tdata) == 32 && SIZEOF(.tbss) == 48 &&
           ADDR(.tbss) == user_prog_end, "invalid static TLS layout")
    ASSERT(user_prog_start == 0x200080 && probe_check >= user_prog_start &&
           probe_check < ADDR(.tdata) && user_prog_end + SIZEOF(.tbss) <= 0x201000,
           "invalid x86 user probe extent")
    /* With --orphan-handling=error, only non-loaded metadata may remain. */
    .symtab 0 : { *(.symtab) }
    .strtab 0 : { *(.strtab) }
    .shstrtab 0 : { *(.shstrtab) }
    /DISCARD/ : { *(.usrprog.pin) *(.note.GNU-stack) *(.eh_frame*) *(.comment) }
}
