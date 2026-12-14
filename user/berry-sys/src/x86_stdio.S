.pushsection .text.berry_x86_send,"ax",@progbits
.globl __berry_x86_channel_send
.hidden __berry_x86_channel_send
.type __berry_x86_channel_send,@function
__berry_x86_channel_send:
    mov %rcx, %r10
    movl ${send_word}, %eax
    syscall
    ret
.size __berry_x86_channel_send, .-__berry_x86_channel_send

.popsection
.pushsection .text.berry_x86_recv,"ax",@progbits
.globl __berry_x86_channel_recv
.hidden __berry_x86_channel_recv
.type __berry_x86_channel_recv,@function
__berry_x86_channel_recv:
    mov %rcx, %r10
    movl ${recv_word}, %eax
    syscall
    ret
.size __berry_x86_channel_recv, .-__berry_x86_channel_recv
.popsection
