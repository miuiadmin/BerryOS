/* X-4：dpgx 单 PT_LOAD 特形链接脚本——berry-exec congruent 门首个真消费者。
 *
 * 现役 musl 族 berry-ld 产物 = 分段多 k（X-4 宿主清点：4-k/3-k 分段，
 * 全走 eager 兜底）——本脚本收单 LOAD：
 *   - 全 file-backed 输出节连排（text/rodata/data/pagepad/tdata）→ k =
 *     file_off − vaddr 单值（−0x200000，页倍数；X-4e 起头的位置见文末）；
 *   - 页齐填充节 `.pagepad`（`. = ALIGN(4096)`）钉在 .data 之后、TLS 模板之前
 *     → 最后一个 file-backed 节的末端恰页齐 → 需求页方案里 bss 与 tbss 全落
 *     零域窗（0x23 src=0 零页臂），不出混合尾页——SHT/shstrtab 尾字节不进
 *     任何窗。
 *   - TLS 模板（PT_TLS）= .tdata 紧接 .tbss，段的长就是模板的长，页齐填充
 *     不进模板。填充原先钉在 .tdata 尾：段长跟着 .tdata 起点在页内的位置走
 *     （不到一页到一页多），每个线程的 TLS 区都按它备；起点落在页首那一小段
 *     时 4096 的放置帽就溢出（tlsscan F1，crt0 的 brk #0x7C1 面可达）——
 *     起点随前面的节的长漂移，换个构建目录就红（2026-11-30 实抓）。
 *     现役没有带初值的线程局部量（.tdata 为空），要保持为空：非空的 .tdata
 *     哪怕是页的整数倍，模板长也超出 4096 的放置帽（tlsscan F1）。末尾的
 *     ASSERT 只拦另一半——非页倍数的 .tdata 让文件尾不页齐。
 * RWX 混装单段 = v1 用户页可执行常态（规则 03 §A14 注），NX 档留 v2。
 *
 * X-4e 修（E 臂首跑全灭根因）：PHDRS 手写块不带 FILEHDR PHDRS 时，lld
 * 把 ELF 头排出所有 LOAD（首段 off=0x1000 起）→ 头不在映像内 →
 * `__ehdr_start` 被解析为 0 → crt0 berry_tls_setup 的 .data 引用槽
 * 存 0 → find_ptls 读 [0+0x20]（e_phoff）→ G1.5 kill 胎 → dpgx_foot
 * w1 早退。阳性对照：stdhello（默认布局）首 LOAD off=0 含头。
 * 修 = FILEHDR PHDRS 把头钉进单 LOAD 头部（k=−0x200000 仍页倍数，
 * filesz 端页齐/tbss 零尾/单 k 全不变式保住）；.text 起点随 SIZEOF_HEADERS
 * 平移。
 */
ENTRY(_start)

PHDRS {
  load PT_LOAD FLAGS(7) FILEHDR PHDRS; /* R+W+X，含 ELF 头 + phdr 表 */
  tls PT_TLS;
}

SECTIONS {
  . = 0x200000 + SIZEOF_HEADERS;
  .text : { *(.text .text.* .init .fini) } :load
  .rodata : {
    *(.rodata .rodata.* .srodata .srodata.*)
    *(.eh_frame .eh_frame_hdr .init_array .fini_array .data.rel.ro)
  } :load
  .data : { *(.data .data.* .sdata .sdata.* .got .got.* .igot.plt) } :load
  /* 页齐填充：单独一个 file-backed 节，在 TLS 模板之前——归装载段（文件尾页齐
     靠它在段内），不归 PT_TLS。 */
  .pagepad : { . = ALIGN(4096); } :load
  /* TLS 模板：tdata（带初值的线程局部量，现为空，要保持为空）紧接 tbss。只收
     名字以 .tdata 或 .tbss 开头的输入节——别的名字的 TLS 输入节（Rust 与 musl
     不产）落在旁边就逃过下面的 ASSERT。 */
  .tdata : { *(.tdata .tdata.*) } :load :tls
  .tbss : { *(.tbss .tbss.*) } :tls
  .bss (NOLOAD) : { *(.bss .bss.* COMMON) } :load
  /DISCARD/ : { *(.comment) *(.note .note.*) }
}
ASSERT(SIZEOF(.tdata) == 0 || SIZEOF(.tdata) % 4096 == 0,
  "dpgx: .tdata（带初值的线程局部量）的长不是页的整数倍——页齐填充在 TLS 模板之前，这份文件字节会让文件尾不页齐；把初值改成运行期初始化（落 .tbss）")
