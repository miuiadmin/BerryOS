/* Deliberately give the diagnostic user ELF a non-page-base entry. */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(user_prog_start)
PHDRS { text PT_LOAD FLAGS(5); }
SECTIONS {
    . = 0x200080;
    .text : {
        KEEP(*(.usrprog))
        KEEP(*(.usrprog.check))
        user_prog_end = .;
    } :text
    ASSERT(user_prog_start == 0x200080 && probe_check >= user_prog_start &&
           probe_check < user_prog_end && user_prog_end <= 0x201000,
           "invalid x86 user probe extent")
    /* With --orphan-handling=error, only non-loaded metadata may remain. */
    .symtab 0 : { *(.symtab) }
    .strtab 0 : { *(.strtab) }
    .shstrtab 0 : { *(.shstrtab) }
    /DISCARD/ : { *(.note.GNU-stack) *(.eh_frame*) *(.comment) }
}
