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
    movq $3, %rax                # EFI-only byte console availability
    syscall
    testq %rax, %rax
    jne .Ldone
    leaq .Lprompt(%rip), %r12
    leaq .Lprompt_end(%rip), %r13
.Lprompt_next:
    movzbq (%r12), %rdi
    movq $5, %rax
    syscall
    cmpq $256, %rax
    je .Lprompt_next
    testq %rax, %rax
    jne 2f
    incq %r12
    cmpq %r13, %r12
    jb .Lprompt_next
    xorq %r14, %r14
.Lread:
    pause
    movq $4, %rax
    syscall
    cmpq $256, %rax
    je .Lread
    cmpq $10, %rax
    je .Lnewline
    cmpq $13, %rax
    je .Lnewline
    cmpq $32, %rax
    jb 2f
    cmpq $126, %rax
    ja 2f
    incq %r14
    cmpq $32, %r14
    ja 2f
    movq %rax, %r15
.Lecho:
    movq %r15, %rdi
    movq $5, %rax
    syscall
    cmpq $256, %rax
    je .Lecho
    testq %rax, %rax
    jne 2f
    jmp .Lread
.Lnewline:
    movq $10, %rdi
    movq $5, %rax
    syscall
    cmpq $256, %rax
    je .Lnewline
    testq %rax, %rax
    jne 2f
.Ldone:
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.Lprompt:
    .ascii "x86-probe> "
.Lprompt_end:
.globl user_prog_end
user_prog_end:
