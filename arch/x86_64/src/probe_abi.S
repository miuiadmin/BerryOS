# Shared by the CPL3 probe and the x86-64 host test. Enter with the ORIGINAL
# stack pointer, not a call frame, and RBX still holding the ping count.
.macro probe_sysv_call fail
    testq $15, %rsp
    jne \fail
    movq %rsp, %r12
    movq (%rsp), %rdi                # argc
    leaq 8(%rsp), %rsi               # &argv[0]
    leaq 16(%rsp,%rdi,8), %rdx       # &argv[argc + 1] = &envp[0]
    call 7f
    cmpq %r12, %rsp
    jne \fail
    cmpq $128, %rbx                  # callee-saved, also needed by SYS_DONE
    jne \fail
    cmpq $0x414249, %rax             # success cookie returned by Rust
    jne \fail
    jmp 8f
7:
    # Observe entry BEFORE any compiler prologue. Tail transfer leaves exactly
    # this return address and RSP for the ordinary three-argument C function.
    leaq 8(%rsp), %rax
    testq $15, %rax
    jne \fail
    cmpq %r12, %rax
    jne \fail
    leaq 16(%rsp), %rcx
    cmpq %rcx, %rsi
    jne \fail
    jmp {check}
8:
.endm
