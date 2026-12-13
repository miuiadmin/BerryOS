.section .usrprog, "ax"
.globl user_prog_start
user_prog_start:
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    movq $1, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq %rsi, %rax
    jne 2f
    incq %rbx
    cmpq $128, %rbx
    jb 1b
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.globl user_prog_end
user_prog_end:
