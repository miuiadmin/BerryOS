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
    subq $48, %rsp               # EFI only: stack within the owned user leaf
    movq %rsp, %rbp
    movb $0, 32(%rbp)           # previous delimiter was CR
.Lnew_line:
    leaq .Lprompt(%rip), %r12
    leaq .Lprompt_end(%rip), %r13
    call .Lprint
    xorq %r14, %r14               # length clamped to capacity
    xorq %r15, %r15               # overflow flag, drain to end of line
.Lread:
    pause
    movq $4, %rax
    syscall
    cmpq $256, %rax
    je .Lread
    cmpq $255, %rax
    ja 2f                        # actual syscall/UART failure
    cmpq $10, %rax
    je .Llf
    movb $0, 32(%rbp)
    cmpq $13, %rax
    je .Lcr
    cmpq $32, %rax
    jb .Loverflow
    cmpq $126, %rax
    ja .Loverflow
    cmpq $32, %r14
    jae .Loverflow
    movb %al, (%rbp,%r14)
    incq %r14
    jmp .Lread
.Loverflow:
    movq $1, %r15
    jmp .Lread
.Lcr:
    movb $1, 32(%rbp)
    jmp .Ldispatch
.Llf:
    cmpb $0, 32(%rbp)
    movb $0, 32(%rbp)            # MOV preserves comparison flags
    jne .Lread
.Ldispatch:
    testq %r15, %r15
    jne .Ltoo_long
    testq %r14, %r14
    je .Lnew_line
    cmpq $4, %r14
    jb .Lunknown
    cmpl $0x6f686365, (%rbp)      # echo
    jne .Lcheck_other
    cmpq $4, %r14
    je .Lnl
    cmpb $32, 4(%rbp)
    jne .Lunknown
    leaq 5(%rbp), %r12
    leaq (%rbp,%r14), %r13
    call .Lprint
.Lnl:
    movq $10, %rdi
    call .Lwrite
    jmp .Lnew_line
.Lcheck_other:
    cmpq $4, %r14
    jne .Lunknown
    cmpl $0x706c6568, (%rbp)      # help
    je .Lhelp_line
    cmpl $0x74697865, (%rbp)      # exit
    jne .Lunknown
    leaq .Lbye(%rip), %r12
    leaq .Lbye_end(%rip), %r13
    call .Lprint
    jmp .Ldone
.Lhelp_line:
    leaq .Lhelp(%rip), %r12
    leaq .Lhelp_end(%rip), %r13
    call .Lprint
    jmp .Lnew_line
.Lunknown:
    leaq .Lbad(%rip), %r12
    leaq .Lbad_end(%rip), %r13
    call .Lprint
    jmp .Lnew_line
.Ltoo_long:
    leaq .Llong(%rip), %r12
    leaq .Llong_end(%rip), %r13
    call .Lprint
    jmp .Lnew_line
.Lprint:
    cmpq %r13, %r12
    jae .Lprinted
    movzbq (%r12), %rdi
    call .Lwrite
    incq %r12
    jmp .Lprint
.Lprinted:
    ret
.Lwrite:
    pushq %rdi
    movq $5, %rax
    syscall
    popq %rdi
    cmpq $256, %rax
    je .Lwrite
    testq %rax, %rax
    jne 2f
    ret
.Ldone:
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.Lprompt:
    .ascii "x86-probe> "
.Lprompt_end:
.Lhelp:
    .ascii "commands: echo help exit\n"
.Lhelp_end:
.Lbad:
    .ascii "unknown command\n"
.Lbad_end:
.Llong:
    .ascii "invalid or overlong line\n"
.Llong_end:
.Lbye:
    .ascii "bye\n"
.Lbye_end:
.globl user_prog_end
user_prog_end:
