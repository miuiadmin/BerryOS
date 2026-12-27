/* Static panic=abort musl guests have no unwinder. Keep lld's default
 * per-window layout, TLS and protections; fit the existing 4 MiB archive. */
SECTIONS { /DISCARD/ : { *(.eh_frame*) *(.gcc_except_table*) } }
INSERT AFTER .text;
