.set TLS_SEED, 0x544c5301
# The same object is linked twice. The kernel keeps only the plain pin;
# the user ELF keeps only the TLS sections. Both RX images end in the same four words.
.section .usrprog.pin, "a", @progbits
    .quad TLS_SEED, TLS_SEED+1, TLS_SEED+2, TLS_SEED+3
.section .tdata.probe, "awT", @progbits
    .balign 8
    .quad TLS_SEED, TLS_SEED+1, TLS_SEED+2, TLS_SEED+3
.section .tbss.probe, "awT", @nobits
    .balign 8
    .zero 48
.section .usrprog, "ax"
.globl user_prog_start
user_prog_start:
    # Before the first write/syscall, verify the actual initial register values.
    testq %rax, %rax
    jne 2f
    testq %rbx, %rbx
    jne 2f
    testq %rcx, %rcx
    jne 2f
    testq %rdx, %rdx
    jne 2f
    testq %rdi, %rdi
    jne 2f
    testq %rsi, %rsi
    jne 2f
    testq %rbp, %rbp
    jne 2f
    testq %r8, %r8
    jne 2f
    testq %r9, %r9
    jne 2f
    testq %r10, %r10
    jne 2f
    testq %r11, %r11
    jne 2f
    testq %r12, %r12
    jne 2f
    testq %r13, %r13
    jne 2f
    testq %r14, %r14
    jne 2f
    testq %r15, %r15
    jne 2f
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    # On the last ping, 3*x+7 wraps to -1. It is data, not a resume flag.
    cmpq $127, %rbx
    jne .Lping
    movabsq $0xaaaaaaaaaaaaaaa8, %rdi
.Lping:
    movq $1, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq $127, %rbx
    jne .Lcheck_ping
    movq $-1, %rsi
.Lcheck_ping:
    cmpq %rsi, %rax
    jne 2f
    incq %rbx
    cmpq $128, %rbx
    jb 1b
    xorl %edi, %edi
    movq $3, %rax                # EFI-only byte console availability
    syscall
    testq %rax, %rax
    jne .Ldone
    # Raw process_exit and tagged handle_duplicate must not alias legacy calls.
    movl $0x33, %eax
    syscall
    cmpq $-95, %rax
    jne 2f
    movl $0x21520002, %eax
    syscall
    cmpq $-95, %rax
    jne 2f
    movl $2, %eax                # legacy DONE cannot terminate a fixed EFI session
    syscall
    cmpq $-95, %rax
    jne 2f
    # Verify the kernel-delivered frame in CPL3 before the first stack write.
    testq $15, %rsp
    jne 2f
    cmpq $1, (%rsp)              # argc
    jne 2f
    cmpq $0, 16(%rsp)            # argv terminator
    jne 2f
    cmpq $0, 32(%rsp)            # envp terminator
    jne 2f
    cmpq $6, 40(%rsp)            # AT_PAGESZ
    jne 2f
    cmpq $4096, 48(%rsp)
    jne 2f
    cmpq $9, 56(%rsp)            # AT_ENTRY
    jne 2f
    leaq user_prog_start(%rip), %rsi
    cmpq %rsi, 64(%rsp)
    jne 2f
    cmpq $0, 72(%rsp)            # AT_NULL pair
    jne 2f
    cmpq $0, 80(%rsp)
    jne 2f
    movq 8(%rsp), %rsi
    leaq .Larg_expected(%rip), %rdi
    movl $(.Larg_end-.Larg_expected), %ecx
    repe cmpsb
    jne 2f
    movq 24(%rsp), %rsi
    leaq .Lenv_expected(%rip), %rdi
    movl $(.Lenv_end-.Lenv_expected), %ecx
    repe cmpsb
    jne 2f
    probe_sysv_call 2f           # EFI only; first stack write is the CALL
    # EFI only: match the 32/80/8 static layout of the linked bsh. Check all
    # ten qwords, including both ends and the tdata/tbss seam, before writes.
    cmpq $0x202050, %fs:0
    jne 2f
    .irp i,0,1,2,3
        cmpq $(TLS_SEED+\i), %fs:(-80+8*\i)
        jne 2f
    .endr
    .irp i,4,5,6,7,8,9
        cmpq $0, %fs:(-80+8*\i)
        jne 2f
    .endr
    .irp i,0,1,2,3,4,5,6,7,8,9
        movq $(128+\i), %fs:(-80+8*\i)
    .endr
    xorl %edi, %edi
    movq $3, %rax                # same non-mutating console query, not a ping
    syscall
    testq %rax, %rax
    jne 2f
    cmpq $0x202050, %fs:0
    jne 2f
    .irp i,0,1,2,3,4,5,6,7,8,9
        cmpq $(128+\i), %fs:(-80+8*\i)
        jne 2f
    .endr
    subq $48, %rsp               # stack within the owned user leaf
    movq %rsp, %rbp
    movb $0, 32(%rbp)           # previous delimiter was CR
    # The byte operations must not grant ambient access, even before claim.
    xorl %edi, %edi
    movl $4, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    movl $65, %edi
    movl $5, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    movl $1, %edi
    movl $3, %eax
    syscall
    testq %rax, %rax
    jle 2f
    movq %rax, 40(%rbp)         # stdout low, stdin high; no pointers
    movl $1, %edi
    movl $3, %eax
    syscall
    cmpq $-13, %rax
    jne 2f
    movl 40(%rbp), %edi          # stdout cannot read
    movl $4, %eax
    syscall
    cmpq $-13, %rax
    jne 2f
    movl 44(%rbp), %edi          # stdin cannot write
    shlq $32, %rdi
    orq $65, %rdi
    movl $5, %eax
    syscall
    cmpq $-13, %rax
    jne 2f
    movl 44(%rbp), %edi          # noncanonical wide alias must not close stdin
    btsq $32, %rdi
    movl ${close_word}, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    movl 40(%rbp), %edi          # even a valid slot cannot alias a wider NR
    movl ${close_word}, %eax
    btsq $32, %rax
    syscall
    cmpq $-95, %rax
    jne 2f
    leaq .Lstack_ok(%rip), %r12
    leaq .Lstack_ok_end(%rip), %r13
    call .Lprint
.Lnew_line:
    leaq .Lprompt(%rip), %r12
    leaq .Lprompt_end(%rip), %r13
    call .Lprint
    xorq %r14, %r14               # length clamped to capacity
    xorq %r15, %r15               # overflow flag, drain to end of line
.Lread:
    pause
    movl 44(%rbp), %edi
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
    movl 44(%rbp), %edi
    movl ${close_word}, %eax
    syscall
    testq %rax, %rax
    jne 2f
    movl 44(%rbp), %edi
    movl $4, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    movl 44(%rbp), %edi
    movl ${close_word}, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    # Only the output slot remains for the final response.
    leaq .Lbye(%rip), %r12
    leaq .Lbye_end(%rip), %r13
    call .Lprint
    movl 40(%rbp), %edi
    movl ${close_word}, %eax
    syscall
    testq %rax, %rax
    jne 2f
    movl 40(%rbp), %edi
    shlq $32, %rdi
    orq $65, %rdi
    movl $5, %eax
    syscall
    cmpq $-9, %rax
    jne 2f
    movl $1, %edi
    movl $3, %eax
    syscall
    cmpq $-13, %rax
    jne 2f
    movl $-37, %edi
    call __berry_x86_process_exit
    ud2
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
    movl 40(%rbp), %eax
    shlq $32, %rax
    orq %rax, %rdi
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
.Larg_expected:
    .asciz "berry-x86-probe"
.Larg_end:
.Lenv_expected:
    .asciz "BERRY_CONSOLE=efi"
.Lenv_end:
.Lstack_ok:
    .ascii "x86 entry registers and stack ok\n"
    .ascii "x86 sysv amd64 call ok\n"
    .ascii "x86 static TLS ok 32 80 8\n"
.Lstack_ok_end:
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
# AP user-mode bring-up probe (x86 shared SMP slice 3). Runs only on an AP under
# an isolated L4: N rounds of SYS_AP_USER_PROBE(69), each reply checked against
# 3*i+7, then DONE(2) with the round count. The kernel side records which CPU
# serviced every round; a BSP-serviced round is a routing failure, not a pass.
.globl ap_user_probe_start
.type ap_user_probe_start, @function
ap_user_probe_start:
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    movq $69, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq %rsi, %rax
    jne 2f
    incq %rbx
    cmpq $64, %rbx
    jb 1b
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.size ap_user_probe_start, . - ap_user_probe_start
.globl ap_route_probe_start
.type ap_route_probe_start, @function
ap_route_probe_start:
    # Slice 4: one of N user tasks routed by the production place(); the kernel
    # records the servicing CPU per task so every AP must appear at least once.
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    movq $69, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq %rsi, %rax
    jne 2f
    incq %rbx
    cmpq $16, %rbx
    jb 1b
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.size ap_route_probe_start, . - ap_route_probe_start
.globl ap_launch_probe_start
.type ap_launch_probe_start, @function
ap_launch_probe_start:
    # Launch-boost probe: one SYS_AP_USER_PROBE(69) immediately at entry — the
    # kernel samples the serving CPU's wake-boost window on this syscall
    # boundary — then DONE(2). No stack, no loop.
    xorl %edi, %edi
    movq $69, %rax
    syscall
    movq $1, %rdi
    movq $2, %rax
    syscall
    ud2
.size ap_launch_probe_start, . - ap_launch_probe_start
.globl ap_preempt_probe_start
.type ap_preempt_probe_start, @function
ap_preempt_probe_start:
    # Slice 6: user-mode preemption stress. 8 rounds; each round does a
    # syscall then a long CPL3 busy loop so the AP timer can interrupt user
    # mode and the slice-expiry path can switch to a sibling task.
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    movq $69, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq %rsi, %rax
    jne 2f
    # CPL3 busy window: ~8M iterations (tens of ms under TCG).
    movl $32000000, %ecx
3:  decq %rcx
    jnz 3b
    incq %rbx
    cmpq $8, %rbx
    jb 1b
    movq %rbx, %rdi
    movq $2, %rax
    syscall
2:  ud2
.size ap_preempt_probe_start, . - ap_preempt_probe_start
.globl ap_unmap_probe_start
.type ap_unmap_probe_start, @function
ap_unmap_probe_start:
    # Slice 8: concurrent-unmap delivery. Each round does a syscall then reads
    # the victim page (0x3B0000). The BSP unmaps that page mid-flight and
    # shoots down the TLB; the read must then fault (#PF, CR2=0x3B0000) and the
    # kernel must kill only this task, not the machine.
    xorl %ebx, %ebx
1:  movq %rbx, %rdi
    movq $69, %rax
    syscall
    leaq 7(%rbx,%rbx,2), %rsi
    cmpq %rsi, %rax
    jne 2f
    movabsq $0x3b0000, %rcx
    movq (%rcx), %rax
    incq %rbx
    jmp 1b
2:  ud2
.size ap_unmap_probe_start, . - ap_unmap_probe_start
    .balign 16, 0                # Deterministic padding before the Rust checker.
