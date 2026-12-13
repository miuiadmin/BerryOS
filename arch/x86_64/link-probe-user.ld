/* Deliberately give the diagnostic user ELF a non-page-base entry. */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(user_prog_start)
PHDRS { text PT_LOAD FLAGS(5); }
SECTIONS {
    . = 0x200080;
    .text : { KEEP(*(.usrprog)) } :text
    /DISCARD/ : { *(.note.GNU-stack) *(.eh_frame*) *(.comment) }
}
