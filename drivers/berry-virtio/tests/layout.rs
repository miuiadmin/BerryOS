//! berry-virtio host 单测（P6 A-3）：split ring 布局/编解码 + virtio-mmio
//! 偏移表——「解析器即产品」纪律，全部纯函数面，QEMU 之前先在 host 盖住。

use berry_virtio::*;

#[test]
fn layout_qsize16_geometry() {
    // vblk 消费档：desc@0(256B) avail@256 used@512，全幅 646B ≤ 单页。
    let lay = RingLayout::new(16).unwrap();
    assert_eq!(lay.desc_off, 0);
    assert_eq!(lay.avail_off, 256);
    assert_eq!(lay.used_off, 512);
    assert_eq!(lay.span(), 512 + 4 + 8 * 16 + 2);
}

#[test]
fn layout_minimal() {
    // qsize=1：desc@0，avail 原始尾 16+4+2+2=24 → used 对齐 256。
    let lay = RingLayout::new(1).unwrap();
    assert_eq!(lay.avail_off, 16);
    assert_eq!(lay.used_off, 256);
    assert_eq!(lay.span(), 256 + 4 + 8 + 2);
}

#[test]
fn layout_single_page_boundary() {
    // 128 恰入单页（span 3590）；256 出页（desc 表独占 4096）——承诺面执法。
    assert!(RingLayout::new(128).is_some());
    assert!(RingLayout::new(256).is_none());
}

#[test]
fn layout_rejects() {
    assert!(RingLayout::new(0).is_none());
    assert!(RingLayout::new(3).is_none()); // 非 2 的幂
    assert!(RingLayout::new(24).is_none());
}

#[test]
fn desc_roundtrip() {
    let lay = RingLayout::new(16).unwrap();
    let mut ring = [0u8; 4096];
    put_desc(&mut ring, &lay, 5, 0x4001_2345, 512, DESC_F_NEXT | DESC_F_WRITE, 6).unwrap();
    assert_eq!(get_u64(&ring, lay.desc_off + 5 * 16).unwrap(), 0x4001_2345);
    assert_eq!(get_u32(&ring, lay.desc_off + 5 * 16 + 8).unwrap(), 512);
    assert_eq!(get_u16(&ring, lay.desc_off + 5 * 16 + 12).unwrap(), 3);
    assert_eq!(get_u16(&ring, lay.desc_off + 5 * 16 + 14).unwrap(), 6);
}

#[test]
fn desc_bounds() {
    let lay = RingLayout::new(16).unwrap();
    let mut ring = [0u8; 4096];
    assert!(put_desc(&mut ring, &lay, 16, 0, 0, 0, 0).is_none()); // idx == qsize
    // 缓冲截断（desc 15 需要到 240+16=256；只给 200；desc 12 到 208 也出界，
    // desc 11 到 192 恰在）。
    let mut short = [0u8; 200];
    assert!(put_desc(&mut short, &lay, 15, 0, 0, 0, 0).is_none());
    assert!(put_desc(&mut short, &lay, 12, 1, 2, 0, 0).is_none());
    assert!(put_desc(&mut short, &lay, 11, 1, 2, 0, 0).is_some()); // 界内不受牵连
}

#[test]
fn publish_first_and_wrap() {
    let lay = RingLayout::new(16).unwrap();
    let mut ring = [0u8; 4096];
    publish(&mut ring, &lay, 3).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), 1); // idx 0→1
    assert_eq!(get_u16(&ring, lay.avail_off + 4).unwrap(), 3); // ring[0]=head

    // 自由运行 idx：预置 20（> qsize，长期跑的真实形态）→ 槽 4 收 head。
    put_u16pub(&mut ring, lay.avail_off + 2, 20);
    publish(&mut ring, &lay, 7).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 4 + 2 * 4).unwrap(), 7);
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), 21);

    // u16 环绕：65535 → 0（wrapping，不 panic）；65535 % 16 = 15 → 槽 15 收。
    put_u16pub(&mut ring, lay.avail_off + 2, 65535);
    publish(&mut ring, &lay, 9).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), 0);
    assert_eq!(get_u16(&ring, lay.avail_off + 4 + 2 * 15).unwrap(), 9);
}

#[test]
fn publish_truncated() {
    let lay = RingLayout::new(16).unwrap();
    // avail idx 字段在 256+2——缓冲只给 256B（差 2 字节）必拒。
    let mut short = [0u8; 256];
    assert!(publish(&mut short, &lay, 0).is_none());
}

#[test]
fn live_handoff_seed_continues_the_device_cursor() {
    let lay = RingLayout::new(16).unwrap();
    let mut ring = [0u8; 4096];
    seed_live(&mut ring, &lay, LIVE_CTRL_PUBLISHED).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), LIVE_CTRL_PUBLISHED);
    assert_eq!(used_idx(&ring, &lay).unwrap(), LIVE_CTRL_PUBLISHED);
    // 其余字节不动，首条命令落槽 5 % 16、序号 6——设备侧游标停在 5，恰好衔接。
    publish(&mut ring, &lay, 0).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 4 + 2 * 5).unwrap(), 0);
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), LIVE_CTRL_PUBLISHED + 1);
    // 环绕：65535 续一条回到 0。
    let mut ring = [0xEEu8; 4096];
    seed_live(&mut ring, &lay, 0xFFFF).unwrap();
    publish(&mut ring, &lay, 1).unwrap();
    assert_eq!(get_u16(&ring, lay.avail_off + 2).unwrap(), 0);
    assert_eq!(get_u16(&ring, lay.avail_off + 4 + 2 * 15).unwrap(), 1);
    // used.idx 落不进页的截断缓冲必拒（avail 先写成、used 后拒——调用方看返回值）。
    let mut short = [0u8; 514];
    assert!(seed_live(&mut short, &lay, 3).is_none());
    // 契约钉板：装载器收尾序五条、活设备四位置满。
    assert_eq!(LIVE_CTRL_PUBLISHED, 5);
    assert_eq!(ST_LIVE, 0xF);
}

#[test]
fn used_face() {
    let lay = RingLayout::new(16).unwrap();
    let mut ring = [0u8; 4096];
    // 设备侧完成形态：used.idx=1、ring[0]=(id=3,len=513)（blk IN 完成长 = 512+1）。
    put_u16pub(&mut ring, lay.used_off + 2, 1);
    ring[lay.used_off + 4..lay.used_off + 8].copy_from_slice(&3u32.to_le_bytes());
    ring[lay.used_off + 8..lay.used_off + 12].copy_from_slice(&513u32.to_le_bytes());
    assert_eq!(used_idx(&ring, &lay).unwrap(), 1);
    assert_eq!(used_ent(&ring, &lay, 0).unwrap(), (3, 513));
    assert!(used_ent(&ring, &lay, 16).is_none()); // i == qsize
}

#[test]
fn wait_step_spins_then_sleeps_then_gives_up() {
    const CAP: u64 = 10_000_000_000;
    for spin in [0u64, 1, 500_000, 3_000_000] {
        // 自旋窗内不睡（窗为零时没有这一段）；自旋窗起一步一睡；到帽放弃（恰在帽上也算到）。
        if spin > 0 {
            assert_eq!(wait_step(0, CAP, spin), WaitStep::Poll);
            assert_eq!(wait_step(spin - 1, CAP, spin), WaitStep::Poll);
        }
        assert_eq!(wait_step(spin, CAP, spin), WaitStep::Sleep);
        assert_eq!(wait_step(CAP - 1, CAP, spin), WaitStep::Sleep);
        assert_eq!(wait_step(CAP, CAP, spin), WaitStep::GiveUp);
        assert_eq!(wait_step(CAP + 1, CAP, spin), WaitStep::GiveUp);
        // 帽比自旋窗短：短帽再短也不许越过帽，帽没到之前照旧轮询。
        assert_eq!(wait_step(spin, spin, spin), WaitStep::GiveUp);
        assert_eq!(wait_step(0, 0, spin), WaitStep::GiveUp);
        assert_eq!(wait_step(1, 0, spin), WaitStep::GiveUp);
        if spin > 0 {
            assert_eq!(wait_step(spin - 1, spin, spin), WaitStep::Poll);
        }
    }
    // 窗为零 = 不自旋，首查不中就睡。
    assert_eq!(wait_step(0, CAP, 0), WaitStep::Sleep);
}

#[test]
fn blk_hdr_encoding() {
    let mut buf = [0xffu8; 32]; // 预置脏值验 reserved 显式清零
    put_blk_hdr(&mut buf, 8, BLK_T_OUT, 0x1234).unwrap();
    assert_eq!(get_u32(&buf, 8).unwrap(), BLK_T_OUT);
    assert_eq!(&buf[12..16], &[0, 0, 0, 0]); // reserved 恒 0
    assert_eq!(get_u64(&buf, 16).unwrap(), 0x1234);
    assert_eq!(&buf[24..32], &[0xff; 8]); // 幅外不扰

    let mut tiny = [0u8; 8];
    assert!(put_blk_hdr(&mut tiny, 0, BLK_T_IN, 0).is_none()); // 放不下 16B
    assert!(put_blk_hdr(&mut buf, 20, BLK_T_IN, 0).is_none()); // 尾越界（20+16>32）
}

#[test]
fn le_read_bounds() {
    let buf = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    assert_eq!(get_u16(&buf, 0).unwrap(), 0x0201);
    assert_eq!(get_u32(&buf, 0).unwrap(), 0x0403_0201);
    assert_eq!(get_u64(&buf, 0).unwrap(), 0x0807_0605_0403_0201);
    assert!(get_u16(&buf, 7).is_none());
    assert!(get_u32(&buf, 5).is_none());
    assert!(get_u64(&buf, 1).is_none());
}

#[test]
fn capacity_config_read() {
    // blk config capacity @CONFIG+0 u64：1MiB/512B = 2048 扇区（smoke 盘容断言源）。
    let mut cfg = [0u8; 8];
    cfg.copy_from_slice(&2048u64.to_le_bytes());
    assert_eq!(get_u64(&cfg, 0).unwrap(), 2048);
}

#[test]
fn mmio_table_invariants() {
    use berry_virtio::mmio::*;
    assert_eq!(MAGIC_VAL, u32::from_le_bytes(*b"virt"));
    assert_eq!(VERSION_MODERN, 2);
    assert_eq!(DEVICE_ID_BLOCK, 2);
    // B1-c：GPU 设备 ID 行 = uapi VIRTIO_ID_GPU（单源 berry-gpuproto，跨
    // crate 等值断言防两侧漂移）；input/net 同族互异。
    assert_eq!(DEVICE_ID_GPU, 16);
    assert_eq!(DEVICE_ID_GPU, berry_gpuproto::DEVICE_ID_GPU);
    assert_ne!(DEVICE_ID_GPU, DEVICE_ID_BLOCK);
    assert_ne!(DEVICE_ID_GPU, DEVICE_ID_INPUT);
    // console/rng（devmgr 驱动表补全刀）：规范 §5.3 Console / §5.4 Entropy =
    // uapi virtio_ids.h VIRTIO_ID_CONSOLE=3 / VIRTIO_ID_RNG=4（左 = crate
    // 常量，右 = 规范字面值）。
    assert_eq!(DEVICE_ID_CONSOLE, 3);
    assert_eq!(DEVICE_ID_RNG, 4);
    // 设备 ID 族六员两两互异（驱动按 did 分派——重号 = 错绑驱动）；GPU 行
    // 跨 crate 单源在上面已钉，这里连它一起进族比对。
    let ids = [
        DEVICE_ID_NETWORK, DEVICE_ID_BLOCK, DEVICE_ID_CONSOLE, DEVICE_ID_RNG,
        DEVICE_ID_GPU, DEVICE_ID_INPUT,
    ];
    for (i, &a) in ids.iter().enumerate() {
        for &b in &ids[i + 1..] {
            assert_ne!(a, b, "device id {a} 重号");
        }
    }
    // 表驱动不变量：全部偏移 4 对齐、互异、且落在规范寄存器空间 [0, 0x100)。
    let offs = [
        MAGIC, VERSION, DEVICE_ID, VENDOR_ID, DEV_FEAT, DEV_FEAT_SEL, DRV_FEAT,
        DRV_FEAT_SEL, Q_SEL, Q_NUM_MAX, Q_NUM, Q_READY, Q_NOTIFY, INT_STATUS,
        INT_ACK, STATUS, Q_DESC_LOW, Q_DESC_HIGH, Q_AVAIL_LOW, Q_AVAIL_HIGH,
        Q_USED_LOW, Q_USED_HIGH, CONFIG_GEN,
    ];
    for (i, &a) in offs.iter().enumerate() {
        assert_eq!(a % 4, 0, "offset 0x{a:x} 未 4 对齐");
        assert!(a < CONFIG);
        for &b in &offs[i + 1..] {
            assert_ne!(a, b, "偏移重复 0x{a:x}");
        }
    }
    // 三对 LOW/HIGH 恒差 4（驱动按 +4 拼高低半）。
    assert_eq!(Q_DESC_HIGH - Q_DESC_LOW, 4);
    assert_eq!(Q_AVAIL_HIGH - Q_AVAIL_LOW, 4);
    assert_eq!(Q_USED_HIGH - Q_USED_LOW, 4);
}

/// 测试挂具：写 LE u16（复用被测的私有 put 不诚实——独立拼字节）。
fn put_u16pub(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn b1c_indirect_feature_pins() {
    // B1-c 两源钉板：DESC_F_INDIRECT=4（规范 §2.6.1 描述符 flags 第三位）
    // 与 VIRTIO_F_INDIRECT_DESC=28（规范 §6 页 0 位序——存掩码值 1<<28，
    // 与 DEV_FEAT 寄存器读数同构）。左 = crate 常量，右 = 规范字面值。
    use berry_virtio::{DESC_F_INDIRECT, DESC_F_NEXT, DESC_F_WRITE, FEAT_INDIRECT_DESC};
    assert_eq!(DESC_F_NEXT, 1);
    assert_eq!(DESC_F_WRITE, 2);
    assert_eq!(DESC_F_INDIRECT, 4);
    assert_eq!(FEAT_INDIRECT_DESC, 1 << 28);
    assert_eq!(FEAT_INDIRECT_DESC, 0x1000_0000);
    // 与页 1 VERSION_1 分页互不污染（DRV_FEAT_SEL 0/1 两写面的取值域）。
    assert_eq!(FEAT_INDIRECT_DESC & berry_virtio::FEAT_VERSION_1, 0);
}

/// 寄存器偏移逐项对规范（两源钉板）。上面的 `mmio_table_invariants` 只查结构不变量
/// （4 对齐、互异、落在 [0, 0x100)、三对 LOW/HIGH 恒差 4）：`Q_READY` 写成 legacy 的
/// `QueuePFN` 0x40、`Q_NUM_MAX` 与 `Q_NUM` 对调、`STATUS` 挪到 0x74，它都放行——
/// 消费方（vblk/vnet/vgpud/gui-inputd/vprobe/berryboot）全按常量名引，只有线那头的
/// 设备认数字。右列 = 规范 §4.2.2「MMIO Device Register Layout」的偏移（与 uapi
/// `virtio_mmio.h` 的 `VIRTIO_MMIO_*` 逐项同值）；左 = crate 常量。新增寄存器常量时
/// 在这张表里加一行。
#[test]
fn mmio_offsets_match_the_virtio_mmio_spec() {
    use berry_virtio::mmio::*;
    let table: [(&str, usize, usize); 24] = [
        ("MagicValue", MAGIC, 0x000),
        ("Version", VERSION, 0x004),
        ("DeviceID", DEVICE_ID, 0x008),
        ("VendorID", VENDOR_ID, 0x00c),
        ("DeviceFeatures", DEV_FEAT, 0x010),
        ("DeviceFeaturesSel", DEV_FEAT_SEL, 0x014),
        ("DriverFeatures", DRV_FEAT, 0x020),
        ("DriverFeaturesSel", DRV_FEAT_SEL, 0x024),
        ("QueueSel", Q_SEL, 0x030),
        ("QueueNumMax", Q_NUM_MAX, 0x034),
        ("QueueNum", Q_NUM, 0x038),
        ("QueueReady", Q_READY, 0x044),
        ("QueueNotify", Q_NOTIFY, 0x050),
        ("InterruptStatus", INT_STATUS, 0x060),
        ("InterruptACK", INT_ACK, 0x064),
        ("Status", STATUS, 0x070),
        ("QueueDescLow", Q_DESC_LOW, 0x080),
        ("QueueDescHigh", Q_DESC_HIGH, 0x084),
        ("QueueAvailLow", Q_AVAIL_LOW, 0x090),
        ("QueueAvailHigh", Q_AVAIL_HIGH, 0x094),
        ("QueueUsedLow", Q_USED_LOW, 0x0a0),
        ("QueueUsedHigh", Q_USED_HIGH, 0x0a4),
        ("ConfigGeneration", CONFIG_GEN, 0x0fc),
        ("Config", CONFIG, 0x100),
    ];
    for (name, got, want) in table {
        assert_eq!(got, want, "mmio::{name}");
    }
}

/// 状态字/特性位/blk 请求类型与扇区粒度/net 头长的两源钉板（左 = crate 常量，右 =
/// 规范字面值）。消费方全按名引，测试里的假设备也读写同一份常量——`ST_DRIVER_OK` 与
/// `ST_FEATURES_OK` 对调后 `ST_LIVE` 仍是 0xF，`ST_LIVE == 0xF` 那条钉板看不出来。
/// 设备 ID 族不在这里：四员在上面的 `mmio_table_invariants`，INPUT 在 `input.rs`，
/// NETWORK 在 devmgr `driver_table_bindings`（查表键取规范字面值的跨 crate 等值）。
#[test]
fn spec_frozen_bits_match_the_virtio_spec() {
    // 设备状态字（规范 §3.1；uapi virtio_config.h 的 VIRTIO_CONFIG_S_ACKNOWLEDGE /
    // _DRIVER / _DRIVER_OK / _FEATURES_OK）。
    assert_eq!(ST_ACKNOWLEDGE, 1);
    assert_eq!(ST_DRIVER, 2);
    assert_eq!(ST_DRIVER_OK, 4);
    assert_eq!(ST_FEATURES_OK, 8);
    // 特性位（uapi virtio_config.h VIRTIO_F_VERSION_1 = 32；virtio_net.h
    // VIRTIO_NET_F_MAC = 5、VIRTIO_NET_F_MRG_RXBUF = 15）。寄存器按 32 位一页分写
    // （*_FEAT_SEL 选页），crate 存的是所在页里的位：VERSION_1 落页 1 的
    // 32 − 32 = 0 位，两个 net 位落页 0。
    assert_eq!(FEAT_VERSION_1, 1);
    assert_eq!(NET_F_MAC, 1 << 5);
    assert_eq!(NET_F_MRG_RXBUF, 1 << 15);
    // virtio-blk 请求类型（规范 §5.2.6；uapi virtio_blk.h 的 VIRTIO_BLK_T_IN /
    // VIRTIO_BLK_T_OUT）。对调 = 读请求变写请求。扇区粒度 512 字节：容量与请求里的
    // sector 都按它计（Linux virtio_blk.c 把 capacity 原样交给
    // set_capacity_and_notify，logical_block_size = SECTOR_SIZE）。
    assert_eq!(BLK_T_IN, 0);
    assert_eq!(BLK_T_OUT, 1);
    assert_eq!(BLK_SECTOR_SZ, 512);
    // virtio-net 请求头 = virtio_net_hdr_mrg_rxbuf：10B 的 virtio_net_hdr 之后跟
    // u16 num_buffers（规范 §5.1.6；uapi virtio_net.h）。按 10B 组包 = 帧被斩头 2B、
    // SLIRP 静默丢弃（A-7 实证，见 NET_HDR_SZ 的文档注释）。
    assert_eq!(NET_HDR_SZ, 12);
}

/// virtio-gpu 2D 控制面的两源钉板（左 = crate 常量，右 = uapi
/// `include/uapi/linux/virtio_gpu.h` 的字面值）。`gpu.rs` 自带的测试把字段位移与
/// padding 钉在字面偏移上，但命令号、应答号、像素格式和请求侧的幅一律按常量名引
/// （`&buf[0..4] == CMD_*.to_le_bytes()`、`hdr.typ == RESP_*`）——号或幅写错时
/// 两头同错、全绿；线那头的设备只认数字。新增 GPU 线上常量时在这张表里加一行。
/// 表里只收别处钉不住的值：控制头、display-info 总幅、mem entry 三项幅有
/// `gpu.rs` 底部的编译期断言，config 幅已被现有测试按 20 字节字面长度钉住。
#[test]
fn gpu_ctrl_types_and_sizes_match_the_uapi_header() {
    use berry_virtio::gpu::*;
    // 2D 命令号：enum virtio_gpu_ctrl_type 自 VIRTIO_GPU_CMD_GET_DISPLAY_INFO = 0x0100
    // 起连号，到 VIRTIO_GPU_CMD_RESOURCE_DETACH_BACKING = 0x0107。
    let cmds: [(&str, u32, u32); 8] = [
        ("GET_DISPLAY_INFO", CMD_GET_DISPLAY_INFO, 0x0100),
        ("RESOURCE_CREATE_2D", CMD_RESOURCE_CREATE_2D, 0x0101),
        ("RESOURCE_UNREF", CMD_RESOURCE_UNREF, 0x0102),
        ("SET_SCANOUT", CMD_SET_SCANOUT, 0x0103),
        ("RESOURCE_FLUSH", CMD_RESOURCE_FLUSH, 0x0104),
        ("TRANSFER_TO_HOST_2D", CMD_TRANSFER_TO_HOST_2D, 0x0105),
        ("RESOURCE_ATTACH_BACKING", CMD_RESOURCE_ATTACH_BACKING, 0x0106),
        ("RESOURCE_DETACH_BACKING", CMD_RESOURCE_DETACH_BACKING, 0x0107),
    ];
    for (name, got, want) in cmds {
        assert_eq!(got, want, "CMD_{name}");
    }
    // 应答号：VIRTIO_GPU_RESP_OK_NODATA = 0x1100、RESP_OK_DISPLAY_INFO = 0x1101；错误
    // 族自 VIRTIO_GPU_RESP_ERR_UNSPEC = 0x1200 起连号（OUT_OF_MEMORY /
    // INVALID_SCANOUT_ID / INVALID_RESOURCE_ID）。
    let resps: [(&str, u32, u32); 6] = [
        ("RESP_OK_NODATA", RESP_OK_NODATA, 0x1100),
        ("RESP_OK_DISPLAY_INFO", RESP_OK_DISPLAY_INFO, 0x1101),
        ("RESP_ERR_UNSPEC", RESP_ERR_UNSPEC, 0x1200),
        ("RESP_ERR_OUT_OF_MEMORY", RESP_ERR_OUT_OF_MEMORY, 0x1201),
        ("RESP_ERR_INVALID_SCANOUT_ID", RESP_ERR_INVALID_SCANOUT_ID, 0x1202),
        ("RESP_ERR_INVALID_RESOURCE_ID", RESP_ERR_INVALID_RESOURCE_ID, 0x1203),
    ];
    for (name, got, want) in resps {
        assert_eq!(got, want, "{name}");
    }
    // 像素格式（enum virtio_gpu_formats）：B8G8R8A8_UNORM = 1、B8G8R8X8_UNORM = 2。
    assert_eq!(FORMAT_B8G8R8X8_UNORM, 2);
    // 幅：按头文件结构体逐字段相加（全 LE，成员间无填充）。括号里是结构体名。
    let sizes: [(&str, usize, usize); 6] = [
        // struct virtio_gpu_rect：x/y/width/height 四 u32。
        ("GPU_RECT_SZ", GPU_RECT_SZ, 16),
        // struct virtio_gpu_resource_create_2d：hdr 24 + resource_id + format +
        // width + height 四 u32。
        ("GPU_RESOURCE_CREATE_2D_SZ", GPU_RESOURCE_CREATE_2D_SZ, 40),
        // struct virtio_gpu_set_scanout：hdr + rect 16 + scanout_id + resource_id。
        ("GPU_SET_SCANOUT_SZ", GPU_SET_SCANOUT_SZ, 48),
        // struct virtio_gpu_resource_flush：hdr + rect + resource_id + padding。
        ("GPU_RESOURCE_FLUSH_SZ", GPU_RESOURCE_FLUSH_SZ, 48),
        // struct virtio_gpu_transfer_to_host_2d：hdr + rect + offset u64 +
        // resource_id + padding。
        ("GPU_TRANSFER_2D_SZ", GPU_TRANSFER_2D_SZ, 56),
        // struct virtio_gpu_resource_attach_backing：hdr + resource_id +
        // nr_entries；_detach_backing 同幅（hdr + resource_id + padding）。
        ("GPU_BACKING_CMD_SZ", GPU_BACKING_CMD_SZ, 32),
    ];
    for (name, got, want) in sizes {
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn rejected_descriptor_keeps_the_ring_intact() {
    let layout = RingLayout::new(16).unwrap();
    for end in 16..32 {
        let mut ring = [0xa5; 32];
        assert_eq!(put_desc(&mut ring[..end], &layout, 1, 42, 512, 1, 2), None);
        assert_eq!(ring, [0xa5; 32], "end={end}");
    }
}

#[test]
fn rejected_seed_keeps_both_indices_intact() {
    let mut layout = RingLayout::new(16).unwrap();
    let mut ring = vec![0xa5; layout.used_off + 3];
    let before = ring.clone();
    for offset in [layout.used_off, usize::MAX - 2, usize::MAX] {
        layout.used_off = offset;
        assert_eq!(seed_live(&mut ring, &layout, 7), None);
        assert_eq!(ring, before);
    }
}
