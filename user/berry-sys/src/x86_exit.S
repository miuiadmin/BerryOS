# Included in the pinned probe and the opt-in berry-sys artifact only.
.globl __berry_x86_process_exit
.hidden __berry_x86_process_exit
.type __berry_x86_process_exit,@function
__berry_x86_process_exit:
    movl ${exit_word}, %eax
    syscall
    ud2
.size __berry_x86_process_exit, .-__berry_x86_process_exit
