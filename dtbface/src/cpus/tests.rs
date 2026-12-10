use super::*;
use crate::{
    FDT_BEGIN_NODE, FDT_END, FDT_END_NODE, FDT_MAGIC, FDT_PROP, FDT_HEADER_LEN, OFF_DT_STRINGS,
    OFF_DT_STRUCT, OFF_MEM_RSVMAP, RSV_TERM_LEN,
};
use std::collections::HashMap;

// ---- 手搓夹具：能放任意一棵树的构造器（结构同 crate 根测试里的 build_dtb）----

#[derive(Clone)]
struct N {
    name: &'static str,
    props: Vec<(&'static str, Vec<u8>)>,
    kids: Vec<N>,
}

fn node(name: &'static str, props: &[(&'static str, Vec<u8>)], kids: Vec<N>) -> N {
    N { name, props: props.to_vec(), kids }
}

fn u(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}

/// 走查路径：名字转字节串。
fn path<'a>(names: &[&'a str]) -> Vec<&'a [u8]> {
    names.iter().map(|n| n.as_bytes()).collect()
}

/// 带结尾 NUL 的字符串属性。
fn s(v: &str) -> Vec<u8> {
    let mut b = v.as_bytes().to_vec();
    b.push(0);
    b
}

/// 两格地址。
fn cells(hi: u32, lo: u32) -> Vec<u8> {
    let mut v = u(hi);
    v.extend(u(lo));
    v
}

struct Dt {
    out: Vec<u8>,
    strings: Vec<u8>,
    offs: HashMap<&'static str, u32>,
}

impl Dt {
    fn name_off(&mut self, n: &'static str) -> u32 {
        if let Some(&o) = self.offs.get(n) {
            return o;
        }
        let o = self.strings.len() as u32;
        self.strings.extend_from_slice(n.as_bytes());
        self.strings.push(0);
        self.offs.insert(n, o);
        o
    }

    fn prop(&mut self, n: &'static str, v: &[u8]) {
        let o = self.name_off(n);
        self.out.extend(u(FDT_PROP));
        self.out.extend(u(v.len() as u32));
        self.out.extend(u(o));
        self.out.extend_from_slice(v);
        self.pad();
    }

    fn pad(&mut self) {
        while self.out.len() & 3 != 0 {
            self.out.push(0);
        }
    }

    fn emit(&mut self, n: &N) {
        self.out.extend(u(FDT_BEGIN_NODE));
        self.out.extend(n.name.as_bytes());
        self.out.push(0);
        self.pad();
        for (pn, pv) in &n.props {
            self.prop(pn, pv);
        }
        for k in &n.kids {
            self.emit(k);
        }
        self.out.extend(u(FDT_END_NODE));
    }
}

/// 根节点 `root` 的一棵树，布局照规范：头、保留区（没有保留项，只有 16 字节的全零终止项）、
/// 结构块、字符串块。
fn build(root: N) -> Vec<u8> {
    let mut d = Dt { out: vec![0; FDT_HEADER_LEN + RSV_TERM_LEN], strings: Vec::new(), offs: HashMap::new() };
    let off_struct = d.out.len() as u32;
    d.emit(&root);
    d.out.extend(u(FDT_END));
    d.pad();
    let off_strings = d.out.len() as u32;
    let strings = std::mem::take(&mut d.strings);
    d.out.extend(strings);
    let total = d.out.len() as u32;
    d.out[0..4].copy_from_slice(&u(FDT_MAGIC));
    d.out[4..8].copy_from_slice(&u(total));
    d.out[OFF_DT_STRUCT..OFF_DT_STRUCT + 4].copy_from_slice(&u(off_struct));
    d.out[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].copy_from_slice(&u(off_strings));
    d.out[OFF_MEM_RSVMAP..OFF_MEM_RSVMAP + 4].copy_from_slice(&u(FDT_HEADER_LEN as u32));
    d.out[20..24].copy_from_slice(&u(17));
    d.out[24..28].copy_from_slice(&u(16));
    d.out
}

// ---- cpu 节点夹具 ----

/// 一个使能的 cpu 节点。
fn cpu(name: &'static str, phandle: u32, reg: Vec<u8>, extra: &[(&'static str, Vec<u8>)]) -> N {
    let mut props: Vec<(&'static str, Vec<u8>)> = vec![
        ("phandle", u(phandle)),
        ("reg", reg),
        ("enable-method", s("psci")),
        ("compatible", s("arm,cortex-a53")),
        ("device_type", s("cpu")),
    ];
    props.extend(extra.iter().cloned());
    node(name, &props, vec![])
}

/// `/cpus` 节点：`cpu-map`（可缺省）在前，cpu 节点在后。
fn cpus_node(addr_cells: u32, map: Option<N>, cpus: Vec<N>) -> N {
    let mut kids = Vec::new();
    if let Some(m) = map {
        kids.push(m);
    }
    kids.extend(cpus);
    node("cpus", &[("#address-cells", u(addr_cells)), ("#size-cells", u(0))], kids)
}

fn topo_of(cpus: N, boot_mpidr: u64) -> Option<CpuTopo> {
    parse_cpu_topo(&build(node("", &[], vec![cpus])), boot_mpidr)
}

/// 两个核，一格地址。
fn two_cpus() -> Vec<N> {
    vec![cpu("cpu@0", 1, u(0), &[]), cpu("cpu@1", 2, u(1), &[])]
}

/// 大中小三个簇，1 + 3 + 4 核：簇里 core 套 thread，地址两格，容量 1024 / 870 / 448。
fn big_little() -> N {
    let cap = |v: u32| ("capacity-dmips-mhz", u(v));
    let thread = |ph: u32| node("thread0", &[("cpu", u(ph))], vec![]);
    let core = |name: &'static str, ph: u32| node(name, &[], vec![thread(ph)]);
    let names = ["core0", "core1", "core2", "core3"];
    let map = node(
        "cpu-map",
        &[],
        vec![
            node("cluster0", &[], vec![core("core0", 1)]),
            node(
                "cluster1",
                &[],
                vec![core("core0", 2), core("core1", 3), core("core2", 4)],
            ),
            node(
                "cluster2",
                &[],
                (0..4usize).map(|i| core(names[i], 5 + i as u32)).collect(),
            ),
        ],
    );
    cpus_node(
        2,
        Some(map),
        vec![
            cpu(
                "cpu@0",
                1,
                cells(0, 0),
                &[
                    cap(1024),
                    ("operating-points-v2", u(10)),
                    ("dynamic-power-coefficient", u(517)),
                ],
            ),
            cpu("cpu@100", 2, cells(0, 0x100), &[cap(870)]),
            cpu("cpu@101", 3, cells(0, 0x101), &[cap(870)]),
            cpu("cpu@102", 4, cells(0, 0x102), &[cap(870)]),
            cpu("cpu@200", 5, cells(0, 0x200), &[cap(448)]),
            cpu("cpu@201", 6, cells(0, 0x201), &[cap(448)]),
            cpu("cpu@202", 7, cells(0, 0x202), &[cap(448)]),
            cpu("cpu@203", 8, cells(0, 0x203), &[cap(448)]),
        ],
    )
}

const NAMES17: [&str; 17] = [
    "cpu@0", "cpu@1", "cpu@2", "cpu@3", "cpu@4", "cpu@5", "cpu@6", "cpu@7", "cpu@8", "cpu@9", "cpu@a", "cpu@b",
    "cpu@c", "cpu@d", "cpu@e", "cpu@f", "cpu@10",
];

// ---- 走查器本身 ----

#[derive(Default)]
struct Rec {
    seen: Vec<(usize, String)>,
    props: Vec<(usize, String)>,
}

impl Visit for Rec {
    fn node(&mut self, d: usize, n: &[u8]) -> Option<bool> {
        self.seen.push((d, String::from_utf8_lossy(n).into_owned()));
        Some(true)
    }
    fn prop(&mut self, d: usize, n: &[u8], _dt: &[u8], _off: usize, _len: usize) -> Option<()> {
        self.props.push((d, String::from_utf8_lossy(n).into_owned()));
        Some(())
    }
}

struct Fail;

impl Visit for Fail {
    fn node(&mut self, d: usize, _n: &[u8]) -> Option<bool> {
        Some(d == 0)
    }
    fn prop(&mut self, _d: usize, _n: &[u8], _dt: &[u8], _off: usize, _len: usize) -> Option<()> {
        None
    }
}

/// 根下 `a { x; b { y; z } }` 与 `c { b { y } }`：两个 `b` 名字一样、父亲不同。
fn two_b_tree() -> Vec<u8> {
    build(node(
        "",
        &[],
        vec![
            node("a", &[("x", u(1))], vec![node("b", &[("y", u(2)), ("z", u(3))], vec![])]),
            node("c", &[], vec![node("b", &[("y", u(4))], vec![])]),
        ],
    ))
}

#[test]
fn walk_matches_whole_path_not_just_the_last_name() {
    let dtb = two_b_tree();
    let mut r = Rec::default();
    walk_tree(&dtb, &path(&["a", "b"]), &mut r).expect("a/b 在");
    assert_eq!(r.seen, vec![(0, "b".to_string())]);
    assert_eq!(r.props, vec![(0, "y".to_string()), (0, "z".to_string())]);
    let mut r = Rec::default();
    walk_tree(&dtb, &path(&["c", "b"]), &mut r).expect("c/b 在");
    assert_eq!(r.props, vec![(0, "y".to_string())], "只收 c 下面那个 b 的属性");
    let mut r = Rec::default();
    walk_tree(&dtb, &path(&["a"]), &mut r).expect("a 在");
    assert_eq!(r.seen, vec![(0, "a".to_string()), (1, "b".to_string())]);
    assert_eq!(
        r.props,
        vec![(0, "x".to_string()), (1, "y".to_string()), (1, "z".to_string())],
        "自己的属性先、子节点的属性后"
    );
}

#[test]
fn walk_rejects_missing_path_empty_path_and_visitor_errors() {
    let dtb = two_b_tree();
    assert!(walk_tree(&dtb, &path(&["zz"]), &mut Rec::default()).is_none(), "路径不存在");
    assert!(walk_tree(&dtb, &path(&["a", "zz"]), &mut Rec::default()).is_none(), "后半截不存在");
    assert!(walk_tree(&dtb, &[], &mut Rec::default()).is_none(), "空路径");
    assert!(walk_tree(&dtb, &path(&["a"]), &mut Fail).is_none(), "收件人说畸形就整次 None");
}

#[test]
fn walk_tolerates_nop_tokens_and_rejects_truncation() {
    let mut dtb = two_b_tree();
    // 在根的名字之后、根的第一个子节点之前插一个 NOP：结构块长 4、字符串块后移 4、总长加 4。
    let at = FDT_HEADER_LEN + RSV_TERM_LEN + 8;
    let mut patched = dtb[..at].to_vec();
    patched.extend(u(FDT_NOP));
    patched.extend(&dtb[at..]);
    let os = u32::from_be_bytes(patched[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].try_into().unwrap()) + 4;
    patched[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].copy_from_slice(&u(os));
    let total = patched.len() as u32;
    patched[4..8].copy_from_slice(&u(total));
    let mut r = Rec::default();
    walk_tree(&patched, &path(&["a", "b"]), &mut r).expect("NOP 不碍事");
    assert_eq!(r.props.len(), 2);
    // 声明长度超实给 = 截断。
    let cut = &dtb[..dtb.len() - 7];
    assert!(walk_tree(cut, &path(&["a"]), &mut r).is_none());
    // 头里把总长说小，结构块在根与 a 开始之后断掉。
    dtb[4..8].copy_from_slice(&u(FDT_HEADER_LEN as u32 + 20));
    assert!(walk_tree(&dtb, &path(&["a"]), &mut r).is_none());
}

#[test]
fn walk_depth_cap_and_node_end_hook() {
    // 四十层嵌套，超过深度上限。
    let mut inner = node("x", &[], vec![]);
    for _ in 0..40 {
        inner = node("x", &[], vec![inner]);
    }
    let dtb = build(node("", &[], vec![node("cpus", &[], vec![node("cpu-map", &[], vec![inner])])]));
    let mut r = Rec::default();
    assert!(walk_tree(&dtb, &path(&["cpus", "cpu-map"]), &mut r).is_none(), "层数超限");
    // node_end：有子节点的收属性节点也要收到一次，且在它的子节点之后。
    #[derive(Default)]
    struct Ends(Vec<usize>);
    impl Visit for Ends {
        fn node(&mut self, _d: usize, _n: &[u8]) -> Option<bool> {
            Some(true)
        }
        fn prop(&mut self, _d: usize, _n: &[u8], _dt: &[u8], _off: usize, _len: usize) -> Option<()> {
            Some(())
        }
        fn node_end(&mut self, d: usize) -> Option<()> {
            self.0.push(d);
            Some(())
        }
    }
    let dtb = two_b_tree();
    let mut e = Ends::default();
    walk_tree(&dtb, &path(&["a"]), &mut e).expect("a 在");
    assert_eq!(e.0, vec![1, 0], "先离子的后离父的");
}

// ---- cpu 节点 ----

#[test]
fn big_little_three_clusters() {
    let t = topo_of(big_little(), 0x8000_0000).expect("核表");
    assert_eq!(t.nr, 8);
    // 启动核是 0 号，其余按文档序。
    let node_idx: Vec<usize> = t.node[..t.nr].iter().map(|&n| n as usize).collect();
    assert_eq!(node_idx, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(
        &t.mpidr[..t.nr],
        &[0, 0x100, 0x101, 0x102, 0x200, 0x201, 0x202, 0x203],
        "MPIDR 照设备树的 reg 原值存，PSCI CPU_ON 用它"
    );
    assert_eq!(&t.capacity_dmips_mhz[..t.nr], &[1024, 870, 870, 870, 448, 448, 448, 448]);
    assert_eq!(&t.opp_table[..t.nr], &[10, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&t.power_coef[..t.nr], &[517, 0, 0, 0, 0, 0, 0, 0]);
    // cpu-map：0 是 cpu-map 自己，1 是 cluster0，4 是 cluster1，11 是 cluster2。
    assert_eq!(t.map.n, 20, "cpu-map 自己、三个簇、八个核、八个线程");
    assert_eq!(&t.cluster[..t.nr], &[1, 4, 4, 4, 11, 11, 11, 11]);
    assert_eq!(t.map.cluster_members(1), 0b0000_0001);
    assert_eq!(t.map.cluster_members(4), 0b0000_1110);
    assert_eq!(t.map.cluster_members(11), 0b1111_0000);
    assert_eq!(t.map.cluster_members(2), 0, "不是簇的下标");
    assert!(t.same_cluster(1, 3) && t.same_cluster(4, 7));
    assert!(!t.same_cluster(0, 1) && !t.same_cluster(3, 4) && !t.same_cluster(0, 7));
    assert_eq!(t.map.core_of(0), Some(2), "core 套 thread：核节点在簇的下一层");
    assert_eq!(t.map.node_of(7), Some(19), "最后一个线程节点");
    assert_eq!(t.map.node_of(8), None, "没有这个 cpu 节点");
    assert_eq!(t.cpu(0).map(|c| c.phandle), Some(1));
    assert_eq!(t.list.n, 8);
    // 查询面的界：核号超出核数给 None 或假，不拿尾槽当真；下标越界不 panic。
    assert!(t.cpu(t.nr).is_none(), "核号等于核数就没有节点");
    assert!(t.cpu(CPUS_MAX + 5).is_none());
    assert!(!t.same_cluster(t.nr, 0) && !t.same_cluster(usize::MAX, 1));
    assert_eq!(&t.node[t.nr..], &[NONE; CPUS_MAX - 8]);
    assert_eq!(t.map.node_of(200), None, "下标折成 i8 会撞上「没挂 cpu」的值，先挡住");
    assert_eq!(t.map.node_of(CPUS_MAX), None);
    assert!(t.map.same_cluster(300, 0) == false);
}

#[test]
fn boot_cpu_is_number_zero_and_flag_bits_do_not_matter() {
    // 启动核的 MPIDR 带 M 位，设备树里没有；按亲和域对上的是 cpu@201。
    let t = topo_of(big_little(), 0x8000_0201).expect("核表");
    let node_idx: Vec<usize> = t.node[..t.nr].iter().map(|&n| n as usize).collect();
    assert_eq!(node_idx, vec![5, 0, 1, 2, 3, 4, 6, 7], "启动核打头，其余照文档序");
    assert_eq!(&t.mpidr[..t.nr], &[0x201, 0, 0x100, 0x101, 0x102, 0x200, 0x202, 0x203]);
    assert_eq!(&t.capacity_dmips_mhz[..t.nr], &[448, 1024, 870, 870, 870, 448, 448, 448]);
    assert_eq!(&t.cluster[..t.nr], &[11, 1, 4, 4, 4, 11, 11, 11]);
    assert_eq!(mpidr_affinity(0x8000_0201), 0x201);
    assert_eq!(mpidr_affinity(0x00FF_00FF_FFFF), 0x00FF_00FF_FFFF, "Aff0 到 Aff3 四个字节都在");
    assert_eq!(mpidr_affinity(0x0100_0000), 0, "MT 位不进亲和域");
    assert_eq!(mpidr_affinity(0x8000_0001 | 1 << 24), 1, "M 位、U 位、MT 位与高二位的实现定义部分不进亲和域");
    // 启动核不在表里。
    assert!(topo_of(big_little(), 0x300).is_none());
    // 亲和域相同的两个使能节点算重复。
    let dup = cpus_node(
        1,
        None,
        vec![cpu("cpu@0", 1, u(0), &[]), cpu("cpu@1", 2, u(0), &[])],
    );
    assert!(topo_of(dup, 0).is_none(), "两个使能的核亲和域相同");
}

#[test]
fn status_forms_decide_which_nodes_get_numbers() {
    let cpus = cpus_node(
        1,
        None,
        vec![
            cpu("cpu@0", 1, u(0), &[("status", s("okay"))]),
            cpu("cpu@1", 2, u(1), &[]),
            cpu("cpu@2", 3, u(2), &[("status", b"ok".to_vec())]),
            cpu("cpu@3", 4, u(3), &[("status", s("disabled"))]),
            cpu("cpu@4", 5, u(4), &[("status", s("reserved"))]),
            cpu("cpu@5", 6, u(5), &[("status", s("fail-netqmq4"))]),
            cpu("cpu@6", 7, u(6), &[("status", s("okay"))]),
        ],
    );
    let dtb = build(node("", &[], vec![cpus]));
    let list = parse_cpus(&dtb).expect("cpu 节点表");
    assert_eq!(list.n, 7, "不使能的也在表里");
    let enabled: Vec<bool> = list.cpus[..list.n].iter().map(|c| c.enabled).collect();
    assert_eq!(enabled, vec![true, true, true, false, false, false, true]);
    let t = parse_cpu_topo(&dtb, 0).expect("核表");
    assert_eq!(t.nr, 4);
    let node_idx: Vec<usize> = t.node[..t.nr].iter().map(|&n| n as usize).collect();
    assert_eq!(node_idx, vec![0, 1, 2, 6], "不使能的不占核号");
    assert!(!t.list.cpus[3].enabled);
    // 启动核自己不使能：拉不起来。
    assert!(parse_cpu_topo(&dtb, 3).is_none());
}

#[test]
fn address_cells_one_or_two_and_reg_length() {
    let one = cpus_node(1, None, vec![cpu("cpu@0", 1, u(0x101), &[]), cpu("cpu@1", 2, u(0x201), &[])]);
    let t = topo_of(one, 0x101).expect("一格地址");
    assert_eq!(&t.mpidr[..t.nr], &[0x101, 0x201]);
    // `#address-cells` 是 3：不认。
    let three = cpus_node(3, None, vec![cpu("cpu@0", 1, u(0), &[])]);
    assert!(topo_of(three, 0).is_none());
    // 说好两格、cpu 节点只给一格。
    let short = cpus_node(2, None, vec![cpu("cpu@0", 1, u(0), &[])]);
    assert!(topo_of(short, 0).is_none());
    // 说好一格、cpu 节点给了两格。
    let long = cpus_node(1, None, vec![cpu("cpu@0", 1, cells(0, 0), &[])]);
    assert!(topo_of(long, 0).is_none());
    // 没有 `#address-cells`：按规范缺省两格。
    let dflt = node(
        "cpus",
        &[],
        vec![cpu("cpu@0", 1, cells(0, 0), &[]), cpu("cpu@1", 2, cells(0, 1), &[])],
    );
    let t = topo_of(dflt, 0).expect("缺省两格");
    assert_eq!(t.nr, 2);
    assert_eq!(t.mpidr[1], 1);
}

#[test]
fn cpu_count_limit() {
    let sixteen: Vec<N> = NAMES17[..16]
        .iter()
        .enumerate()
        .map(|(i, &n)| cpu(n, 1 + i as u32, u(i as u32), &[]))
        .collect();
    let t = topo_of(cpus_node(1, None, sixteen), 0).expect("十六个核装得下");
    assert_eq!(t.nr, CPUS_MAX);
    assert_eq!(t.mpidr[15], 15);
    let seventeen: Vec<N> = NAMES17
        .iter()
        .enumerate()
        .map(|(i, &n)| cpu(n, 1 + i as u32, u(i as u32), &[]))
        .collect();
    let dtb = build(node("", &[], vec![cpus_node(1, None, seventeen)]));
    assert!(parse_cpus(&dtb).is_none(), "第十七个核装不下");
    assert!(parse_cpu_topo(&dtb, 0).is_none());
    // 不使能的第十七个核同样装不下——表里连不使能的也放。
    let mut seventeen: Vec<N> = NAMES17
        .iter()
        .enumerate()
        .map(|(i, &n)| cpu(n, 1 + i as u32, u(i as u32), &[]))
        .collect();
    seventeen[16].props.push(("status", s("disabled")));
    let dtb = build(node("", &[], vec![cpus_node(1, None, seventeen)]));
    assert!(parse_cpus(&dtb).is_none());
}

#[test]
fn missing_or_broken_tree_is_none() {
    assert!(parse_cpus(&[]).is_none());
    assert!(parse_cpu_topo(&[0u8; 64], 0).is_none(), "坏魔数");
    let no_cpus = build(node("", &[], vec![node("timer", &[("clock-frequency", u(1))], vec![])]));
    assert!(parse_cpus(&no_cpus).is_none(), "没有 /cpus");
    let empty_cpus = build(node("", &[], vec![node("cpus", &[("#address-cells", u(1))], vec![])]));
    let list = parse_cpus(&empty_cpus).expect("/cpus 在、里面没有 cpu：空表");
    assert_eq!(list.n, 0);
    assert!(parse_cpu_topo(&empty_cpus, 0).is_none(), "没有启动核");
    let dtb = build(node("", &[], vec![cpus_node(1, None, two_cpus())]));
    assert!(parse_cpus(&dtb[..dtb.len() - 5]).is_none(), "截断");
    // 名字叫 cpu、没有 device_type：不算 cpu 节点。
    let not_cpu = node(
        "cpus",
        &[("#address-cells", u(1))],
        vec![node("cpu@0", &[("reg", u(0)), ("compatible", s("arm,cortex-a53"))], vec![])],
    );
    assert_eq!(parse_cpus(&build(node("", &[], vec![not_cpu]))).expect("空表").n, 0);
}

#[test]
fn siblings_without_usable_reg_are_ignored() {
    let cpus = node(
        "cpus",
        &[("#address-cells", u(2)), ("#size-cells", u(0))],
        vec![
            node("idle-states", &[("compatible", s("arm,idle-state"))], vec![node("cpu-sleep-0", &[], vec![])]),
            node("opp-table-0", &[("opp-shared", vec![]), ("compatible", s("operating-points-v2"))], vec![]),
            node("l2-cache0", &[("reg", u(0x100)), ("compatible", s("cache"))], vec![]),
            cpu("cpu@0", 1, cells(0, 0), &[]),
            cpu("cpu@1", 2, cells(0, 1), &[]),
        ],
    );
    let t = topo_of(cpus, 0).expect("兄弟节点不碍事");
    assert_eq!(t.nr, 2);
    assert_eq!(&t.mpidr[..2], &[0, 1]);
}

// ---- cpu-map ----

#[test]
fn cpu_map_absent_or_broken_only_drops_clusters() {
    let plain = topo_of(cpus_node(1, None, two_cpus()), 0).expect("没有 cpu-map");
    assert_eq!(plain.nr, 2);
    assert_eq!(plain.map, CpuMap::EMPTY);
    assert_eq!(&plain.cluster[..2], &[NONE, NONE]);
    assert!(!plain.same_cluster(0, 1), "都没有簇层不等于同簇");
    assert_eq!(plain.map.cluster_of(0), None);

    let dangling = node("cpu-map", &[], vec![node("cluster0", &[], vec![node("core0", &[("cpu", u(99))], vec![])])]);
    let t = topo_of(cpus_node(1, Some(dangling), two_cpus()), 0).expect("cpu-map 坏了核表还在");
    assert_eq!((t.nr, t.map.n), (2, 0), "指向不存在的 phandle");

    let twice = node(
        "cpu-map",
        &[],
        vec![node("cluster0", &[], vec![node("core0", &[("cpu", u(1))], vec![]), node("core1", &[("cpu", u(1))], vec![])])],
    );
    let t = topo_of(cpus_node(1, Some(twice), two_cpus()), 0).expect("核表还在");
    assert_eq!(t.map.n, 0, "一个 cpu 挂两处");

    let two_in_one = node("cpu-map", &[], vec![node("cluster0", &[], vec![node("core0", &[("cpu", u(1)), ("cpu", u(2))], vec![])])]);
    let t = topo_of(cpus_node(1, Some(two_in_one), two_cpus()), 0).expect("核表还在");
    assert_eq!(t.map.n, 0, "一个节点挂两个 cpu");

    let zero = node("cpu-map", &[], vec![node("cluster0", &[], vec![node("core0", &[("cpu", u(0))], vec![])])]);
    let t = topo_of(cpus_node(1, Some(zero), two_cpus()), 0).expect("核表还在");
    assert_eq!(t.map.n, 0, "phandle 0 指不到谁");

    let mut fat = N { name: "cpu-map", props: vec![], kids: vec![] };
    for _ in 0..CPU_MAP_NODES_MAX - 1 {
        fat.kids.push(node("x", &[], vec![]));
    }
    let t = topo_of(cpus_node(1, Some(fat.clone()), two_cpus()), 0).expect("核表");
    assert_eq!(t.map.n, CPU_MAP_NODES_MAX, "恰好装满");
    fat.kids.push(node("x", &[], vec![]));
    let t = topo_of(cpus_node(1, Some(fat), two_cpus()), 0).expect("核表还在");
    assert_eq!(t.map.n, 0, "节点数超上限");
}

#[test]
fn nested_clusters_sockets_and_threads() {
    let thread = |n: &'static str, ph: u32| node(n, &[("cpu", u(ph))], vec![]);
    let map = node(
        "cpu-map",
        &[],
        vec![node(
            "socket0",
            &[],
            vec![
                node(
                    "cluster0",
                    &[],
                    vec![
                        node("cluster0", &[], vec![node("core0", &[], vec![thread("thread0", 1), thread("thread1", 2)])]),
                        node("cluster1", &[], vec![node("core0", &[], vec![thread("thread0", 3)])]),
                    ],
                ),
                node("cluster1", &[], vec![node("core0", &[], vec![thread("thread0", 4)])]),
            ],
        )],
    );
    let t = topo_of(
        cpus_node(
            1,
            Some(map),
            vec![cpu("cpu@0", 1, u(0), &[]), cpu("cpu@1", 2, u(1), &[]), cpu("cpu@2", 3, u(2), &[]), cpu("cpu@3", 4, u(3), &[])],
        ),
        0,
    )
    .expect("核表");
    // 0 cpu-map、1 socket0、2 外层 cluster0、3 内层 cluster0、4 core0、5 thread0、6 thread1、
    // 7 cluster1、8 core0、9 thread0、10 socket0 下面的 cluster1、11 core0、12 thread0。
    assert_eq!(t.map.n, 13);
    assert_eq!(t.map.nodes[0], TopoNode { parent: NONE, kind: TopoKind::Other, cpu: -1 });
    assert_eq!(t.map.nodes[1], TopoNode { parent: 0, kind: TopoKind::Socket, cpu: -1 });
    assert_eq!(t.map.nodes[5], TopoNode { parent: 4, kind: TopoKind::Thread, cpu: 0 });
    assert_eq!(t.map.nodes[10], TopoNode { parent: 1, kind: TopoKind::Cluster, cpu: -1 });
    // 离得最近的 cluster：两个超线程在内层 cluster0，第三个核在它的兄弟 cluster1 里，
    // 第四个核在 socket0 下面的另一层 cluster1 里。
    assert_eq!(&t.cluster[..t.nr], &[3, 3, 7, 10]);
    assert!(t.same_cluster(0, 1) && !t.same_cluster(0, 2) && !t.same_cluster(2, 3));
    assert_eq!(t.map.cluster_members(3), 0b0011);
    assert_eq!(t.map.cluster_members(7), 0b0100);
    assert_eq!(t.map.cluster_members(10), 0b1000);
    // 两个超线程同一个核；另两个核各自一个。
    assert_eq!((t.map.core_of(0), t.map.core_of(1), t.map.core_of(2), t.map.core_of(3)), (Some(4), Some(4), Some(8), Some(11)));
}

#[test]
fn topo_kind_by_name_prefix() {
    assert_eq!(TopoKind::of(b"socket0"), TopoKind::Socket);
    assert_eq!(TopoKind::of(b"cluster12"), TopoKind::Cluster);
    assert_eq!(TopoKind::of(b"core0"), TopoKind::Core);
    assert_eq!(TopoKind::of(b"thread1"), TopoKind::Thread);
    assert_eq!(TopoKind::of(b"cpu-map"), TopoKind::Other);
    assert_eq!(TopoKind::of(b"cores"), TopoKind::Core, "只看前缀");
    assert_eq!(TopoKind::of(b"cor"), TopoKind::Other);
    assert_eq!(TopoKind::of(b""), TopoKind::Other);
}

// ---- 外部锚：QEMU 写出来的 /cpus（夹具在 [`super::qemu_smp8`]）----

#[test]
fn qemu_virt_eight_core_cpus_node() {
    let dtb = qemu_smp8::QEMU_VIRT_SMP8_CPUS;
    let list = parse_cpus(dtb).expect("QEMU 的 cpu 节点表");
    assert_eq!(list.n, 8);
    for (i, c) in list.cpus[..8].iter().enumerate() {
        assert_eq!(c.mpidr, i as u64, "一格地址，reg 就是核号");
        assert_eq!(c.phandle, 0x8008 - i as u32, "QEMU 把 phandle 倒着发给 cpu@0 到 cpu@7");
        assert!(c.enabled, "没有 status 属性");
        assert_eq!((c.capacity_dmips_mhz, c.opp_table, c.power_coef), (0, 0, 0), "QEMU 不给算力与功耗");
    }
    let t = parse_cpu_topo(dtb, 0x8000_0003).expect("核表");
    let node_idx: Vec<usize> = t.node[..t.nr].iter().map(|&n| n as usize).collect();
    assert_eq!(node_idx, vec![3, 0, 1, 2, 4, 5, 6, 7], "启动核打头，寄存器值的 M 位不影响对号");
    assert_eq!(t.nr, 8);
    // 0 cpu-map、1 socket0、2 cluster0、3 到 10 是 core0 到 core7，各挂一个核。
    assert_eq!(t.map.n, 11);
    assert_eq!(t.map.nodes[1], TopoNode { parent: 0, kind: TopoKind::Socket, cpu: -1 });
    assert_eq!(t.map.nodes[2], TopoNode { parent: 1, kind: TopoKind::Cluster, cpu: -1 });
    for i in 0..8usize {
        assert_eq!(t.map.nodes[3 + i], TopoNode { parent: 2, kind: TopoKind::Core, cpu: i as i8 });
        assert_eq!(t.map.cluster_of(i), Some(2), "八个核同一个簇");
        assert_eq!(t.map.core_of(i), Some(3 + i));
    }
    assert_eq!(&t.cluster[..t.nr], &[2; 8]);
    assert_eq!(t.map.cluster_members(2), 0b1111_1111);
    assert!(t.same_cluster(0, 7));
}
