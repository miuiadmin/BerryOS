# Only the real-mode fragment + GDT below are copied. Use physical addresses
# (not PC-relative references back into the linked image) until the far jump.
.section .rodata.pvh_ap,"a"
.code16
.globl pvh_ap_begin, pvh_ap_end
pvh_ap_begin:
    cli
    cld
    xorw %ax, %ax
    movw %ax, %ds
    lgdtl {page} + (.Lap_gdtr - pvh_ap_begin)
    movl %cr0, %eax
    orl $1, %eax
    movl %eax, %cr0
    ljmpl $0x18, $.Lap_protected
.balign 8
.Lap_gdt:
    .quad 0
    .quad 0x00af9b000000ffff  # 08 long code, accessed
    .quad 0x00cf93000000ffff  # 10 data, accessed
    .quad 0x00cf9b000000ffff  # 18 protected code, accessed
.Lap_gdtr:
    .word 31
    .long {page} + (.Lap_gdt - pvh_ap_begin)
pvh_ap_end:

.section .text,"ax"
.code32
.Lap_protected:
    movl $0x10, %eax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movl %cr4, %eax
    orl $0x20, %eax
    movl %eax, %cr4
    movl $pml4, %eax
    movl %eax, %cr3
    movl $0xc0000080, %ecx
    rdmsr
    orl $0x100, %eax
    wrmsr
    movl %cr0, %eax
    orl $0x80000000, %eax
    movl %eax, %cr0
    ljmp $0x08, $.Lap_long

.code64
.Lap_long:
    # Replace the 16→64 trampoline GDT with the kernel GDT before any code
    # can touch per-CPU TSS descriptors or take an interrupt.
    lgdt {gdtr}(%rip)
    movl $0x10, %eax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    # No stack or mutable launch mailbox until the hardware ID is resolved.
    # CPU0 and all unrecognised IDs map to slot zero, never to an AP stack.
    movl $1, %eax
    cpuid
    shrl $24, %ebx
    leaq {slots}(%rip), %rdx
    movzbl (%rdx,%rbx), %edi
    testl %edi, %edi
    jz pvh_ap_fault
    cmpl ${max_cpus}, %edi
    jae pvh_ap_fault
    imull ${stack_size}, %edi, %eax
    leaq {stacks}(%rip), %rsp
    addq %rax, %rsp
    xorq %rbp, %rbp
    # Kernel-only APs still start with firmware/undefined FS/GS bases; clear
    # both selectors so no AP kernel path can dereference a stale user base.
    xorl %eax, %eax
    movw %ax, %fs
    movw %ax, %gs
    # Refresh the hidden CS cache against the kernel GDT (selector 0x08):
    # lgdt alone leaves the trampoline GDT's descriptor cached in CS.
    pushq $0x08
    leaq .Lap_cs_done(%rip), %rax
    pushq %rax
    lretq
.Lap_cs_done:
    call {entry}
.globl pvh_ap_fault
pvh_ap_fault:
    cli
1:  hlt
    jmp 1b

.globl pvh_spurious
pvh_spurious:
    iretq                        # LAPIC spurious interrupts have no ISR bit / EOI

# Same soft-float, no-red-zone SysV target as timer_isr. Each IDT gate carries
# its vector through r12; the common stub saves the interrupted rdi on the
# hardware stack before using it for the Rust argument. This avoids the old
# ISR-bit guessing path when two APIC vectors are pending together.
.globl pvh_ping
pvh_ping:
    pushq %r12
    pushq %rdi
    movq $0xe3, %r12
    jmp pvh_irq_common
.globl pvh_pong
pvh_pong:
    pushq %r12
    pushq %rdi
    movq $0xe4, %r12
    jmp pvh_irq_common
.globl pvh_bell
pvh_bell:
    pushq %r12
    pushq %rdi
    movq $0xe5, %r12
    jmp pvh_irq_common
.globl pvh_resched
pvh_resched:
    pushq %r12
    pushq %rdi
    movq $0xe1, %r12
    jmp pvh_irq_common
.globl pvh_tlb
pvh_tlb:
    pushq %r12
    pushq %rdi
    movq $0xe2, %r12
    jmp pvh_irq_common
.globl pvh_timer
pvh_timer:
    pushq %r12
    pushq %rdi
    movq $0xe6, %r12
    jmp pvh_irq_common

pvh_irq_common:
    cld
    pushq %rbp
    movq %rsp, %rbp
    pushq %rax
    pushq %rcx
    pushq %rdx
    pushq %rdi
    pushq %rsi
    pushq %r8
    pushq %r9
    pushq %r10
    pushq %r11
    movq %r12, %rdi
    andq $-16, %rsp
    call {handler}
    leaq -72(%rbp), %rsp
    popq %r11
    popq %r10
    popq %r9
    popq %r8
    popq %rsi
    popq %rdi
    popq %rdx
    popq %rcx
    popq %rax
    popq %rbp
    popq %rdi
    popq %r12
    iretq
