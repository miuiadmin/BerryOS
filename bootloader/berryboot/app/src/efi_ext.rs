//! EFI 绑定补面：`berry-efi` 没有的运行期服务与 GOP Blt 的类型化绑定（车道
//! 纪律：`berry-efi` 只引用不改——补面住本 crate，`needs_elsewhere` 记一笔供
//! 上游并入）。形态与 `berry-efi` 同款：`#[repr(C)]` 跨界结构 + 只类型化用到的
//! 槽，其余具名 `*mut c_void` 占位保偏移可审计；host 测试钉板偏移（C-ABI 对齐
//! 坑的第一道闸）。
//!
//! 依据：UEFI 规范 2.10 §4.5（EFI_RUNTIME_SERVICES）、§12.9（GOP Blt）、
//! §3.1.3（AllocatePages 的 AllocateMaxAddress）、§8.2（变量属性）、
//! §3.6.2（gEfiGlobalVariableGuid）。

use berry_efi::{EfiGuid, EfiStatus, EfiTableHeader};
use core::ffi::c_void;

/// AllocatePages 的分配类型：**不高于给定地址**的最高空闲页（B5：第 0 帧
/// 缓冲、日志页、DMA 页都要落进内核映射窗 `[DRAM_BASE, DRAM_TOP)`——
/// `AllocateAnyPages` 在 256M 机型上会落到 `0x4c7a0000` 一带的上半区）。
pub const EFI_ALLOCATE_MAX_ADDRESS: u32 = 1;

/// 变量属性：非易失 + 引导服务可访问 + 运行期可访问（B1：`Timeout` 归零
/// 写回要跨重启生效，三位都要）。
pub const EFI_VARIABLE_NON_VOLATILE: u32 = 0x0000_0001;
pub const EFI_VARIABLE_BOOTSERVICE_ACCESS: u32 = 0x0000_0002;
pub const EFI_VARIABLE_RUNTIME_ACCESS: u32 = 0x0000_0004;

/// gEfiGlobalVariableGuid（8BE4DF61-93CA-11D2-AA0D-00E098032B8C）——UEFI 全局
/// 变量命名空间（`Timeout`、`BootOrder`、`Boot####` 都在此）。
pub const EFI_GLOBAL_VARIABLE_GUID: EfiGuid = EfiGuid {
    data1: 0x8BE4_DF61,
    data2: 0x93CA,
    data3: 0x11D2,
    data4: [0xAA, 0x0D, 0x00, 0xE0, 0x98, 0x03, 0x2B, 0x8C],
};

/// GOP Blt 操作（UEFI 规范 §12.9 `EFI_GRAPHICS_OUTPUT_BLT_OPERATION`：0 VideoFill、
/// 1 VideoToBltBuffer、2 BufferToVideo、3 VideoToVideo——本 crate 只用 0；2 只在测试里钉值）。
pub const EFI_BLT_VIDEO_FILL: u32 = 0;
pub const EFI_BLT_BUFFER_TO_VIDEO: u32 = 2;

/// `EFI_GRAPHICS_OUTPUT_BLT_PIXEL`：内存序 B、G、R、X——与本仓 XRGB8888 小端
/// 写法（`0xFFRRGGBB` → 字节 B,G,R,X）同字节序，帧缓冲可当 BltBuffer 直传。
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EfiGraphicsOutputBltPixel {
    pub blue: u8,
    pub green: u8,
    pub red: u8,
    pub reserved: u8,
}

impl EfiGraphicsOutputBltPixel {
    /// 由 `0xRRGGBB` 造像素（X 字节照帧内黑写 `0xFF`）。
    pub const fn from_rgb(rgb: u32) -> Self {
        EfiGraphicsOutputBltPixel {
            blue: rgb as u8,
            green: (rgb >> 8) as u8,
            red: (rgb >> 16) as u8,
            reserved: 0xFF,
        }
    }
}

/// GOP `Blt` 槽（`EfiGraphicsOutputProtocol.blt` @16，`berry-efi` 里是 `*mut c_void`）。
pub type EfiGopBlt = unsafe extern "C" fn(
    this: *mut berry_efi::EfiGraphicsOutputProtocol,
    blt_buffer: *mut EfiGraphicsOutputBltPixel,
    blt_operation: u32,
    source_x: usize,
    source_y: usize,
    destination_x: usize,
    destination_y: usize,
    width: usize,
    height: usize,
    delta: usize,
) -> EfiStatus;

/// BootServices `FreePages` 槽（@48，`berry-efi` 里是 `*mut c_void`）：
/// `FreePages(Memory: u64, Pages: usize) -> Status`。
pub type EfiFreePages = unsafe extern "C" fn(memory: u64, pages: usize) -> EfiStatus;

/// EFI_RUNTIME_SERVICES（136B 全表）——`GetVariable`/`SetVariable` 类型化
/// （B1 `Timeout` 归零），其余槽具名占位。布局依据 UEFI 规范 §4.5 逐字
/// （表头 24B 后 14 枚函数指针）。
#[repr(C)]
pub struct EfiRuntimeServices {
    pub hdr: EfiTableHeader,                               // @0
    pub get_time: *mut c_void,                             // @24
    pub set_time: *mut c_void,                             // @32
    pub get_wakeup_time: *mut c_void,                      // @40
    pub set_wakeup_time: *mut c_void,                      // @48
    pub set_virtual_address_map: *mut c_void,              // @56
    pub convert_pointer: *mut c_void,                      // @64
    pub get_variable: unsafe extern "C" fn(
        variable_name: *const u16,   // NUL 结尾 UCS-2 变量名
        vendor_guid: *const EfiGuid, // 命名空间 GUID
        attributes: *mut u32,        // 出参：变量属性（可空）
        data_size: *mut usize,       // 入参 = 缓冲字节长；出参 = 变量实长（或所需长）
        data: *mut c_void,           // 出参缓冲（可为空以探长）
    ) -> EfiStatus,                                        // @72
    pub get_next_variable_name: *mut c_void,               // @80
    pub set_variable: unsafe extern "C" fn(
        variable_name: *const u16,
        vendor_guid: *const EfiGuid,
        attributes: u32,       // 写入的属性位
        data_size: usize,      // 变量长（0 = 删除）
        data: *const c_void,   // 变量值
    ) -> EfiStatus,                                        // @88
    pub get_next_high_monotonic_count: *mut c_void,        // @96
    pub reset_system: *mut c_void,                         // @104
    pub update_capsule: *mut c_void,                       // @112
    pub query_capsule_capabilities: *mut c_void,           // @120
    pub query_variable_info: *mut c_void,                  // @128
}

/// 从 SystemTable 的 `runtime_services`（`*mut c_void` @88）取运行期服务表；
/// 空指针返 `None`。
pub fn runtime_services(st: &berry_efi::EfiSystemTable) -> Option<&EfiRuntimeServices> {
    if st.runtime_services.is_null() {
        return None;
    }
    // SAFETY：调用方已验 SystemTable 签名；表指针由固件提供、应用生命周期内常驻。
    Some(unsafe { &*(st.runtime_services as *const EfiRuntimeServices) })
}

/// 把 `*mut c_void` 槽转成类型化函数指针（空指针返 `None`——调用方按「固件
/// 没有这个服务」降级）。
pub fn typed<T>(slot: *mut c_void) -> Option<T>
where
    T: Copy,
{
    if slot.is_null() {
        return None;
    }
    // SAFETY：槽宽 = 指针宽（表布局由 const 断言钉）；调用方保证签名正确。
    Some(unsafe { core::mem::transmute_copy(&slot) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_efi::{EFI_NOT_FOUND, EFI_SUCCESS};
    use core::mem::{offset_of, size_of};

    #[test]
    fn runtime_services_layout() {
        assert_eq!(size_of::<EfiRuntimeServices>(), 136);
        assert_eq!(offset_of!(EfiRuntimeServices, hdr), 0);
        assert_eq!(offset_of!(EfiRuntimeServices, get_time), 24);
        assert_eq!(offset_of!(EfiRuntimeServices, set_virtual_address_map), 56);
        assert_eq!(offset_of!(EfiRuntimeServices, get_variable), 72);
        assert_eq!(offset_of!(EfiRuntimeServices, get_next_variable_name), 80);
        assert_eq!(offset_of!(EfiRuntimeServices, set_variable), 88);
        assert_eq!(offset_of!(EfiRuntimeServices, get_next_high_monotonic_count), 96);
        assert_eq!(offset_of!(EfiRuntimeServices, reset_system), 104);
        assert_eq!(offset_of!(EfiRuntimeServices, update_capsule), 112);
        assert_eq!(offset_of!(EfiRuntimeServices, query_capsule_capabilities), 120);
        assert_eq!(offset_of!(EfiRuntimeServices, query_variable_info), 128);
    }

    #[test]
    fn blt_pixel_is_xrgb_le() {
        assert_eq!(size_of::<EfiGraphicsOutputBltPixel>(), 4);
        assert_eq!(offset_of!(EfiGraphicsOutputBltPixel, blue), 0);
        assert_eq!(offset_of!(EfiGraphicsOutputBltPixel, green), 1);
        assert_eq!(offset_of!(EfiGraphicsOutputBltPixel, red), 2);
        assert_eq!(offset_of!(EfiGraphicsOutputBltPixel, reserved), 3);
        // 与 berry_bootprogress 的像素写法同字节：0xFFRRGGBB 小端 = B,G,R,X。
        let px = EfiGraphicsOutputBltPixel::from_rgb(0x2A2A2E);
        let bytes: [u8; 4] = unsafe { core::mem::transmute(px) };
        assert_eq!(bytes, [0x2E, 0x2A, 0x2A, 0xFF]);
        assert_eq!(berry_bootprogress::TRACK.to_le_bytes(), [0x2E, 0x2A, 0x2A, 0xFF]);
    }

    #[test]
    fn constants_pinned() {
        assert_eq!(EFI_ALLOCATE_MAX_ADDRESS, 1);
        assert_eq!(EFI_VARIABLE_NON_VOLATILE | EFI_VARIABLE_BOOTSERVICE_ACCESS | EFI_VARIABLE_RUNTIME_ACCESS, 7);
        let g = EFI_GLOBAL_VARIABLE_GUID;
        assert_eq!(g.data1, 0x8BE4DF61);
        assert_eq!(g.data2, 0x93CA);
        assert_eq!(g.data3, 0x11D2);
        assert_eq!(g.data4, [0xAA, 0x0D, 0x00, 0xE0, 0x98, 0x03, 0x2B, 0x8C]);
        assert_eq!(g.data1.to_le_bytes(), [0x61, 0xDF, 0xE4, 0x8B]);
        assert_eq!((EFI_BLT_VIDEO_FILL, EFI_BLT_BUFFER_TO_VIDEO), (0, 2));
    }

    #[test]
    fn typed_slot_transmutes_and_rejects_null() {
        unsafe extern "C" fn fake_free_pages(_: u64, _: usize) -> EfiStatus {
            0
        }
        let f: EfiFreePages = fake_free_pages;
        let slot = f as *mut c_void;
        let back: Option<EfiFreePages> = typed(slot);
        assert_eq!(unsafe { back.unwrap()(0x4000_0000, 1) }, 0);
        assert!(typed::<EfiFreePages>(core::ptr::null_mut()).is_none());
    }

    unsafe extern "C" fn stub_get_variable(
        _: *const u16,
        _: *const EfiGuid,
        _: *mut u32,
        _: *mut usize,
        _: *mut c_void,
    ) -> EfiStatus {
        EFI_NOT_FOUND
    }

    unsafe extern "C" fn stub_set_variable(_: *const u16, _: *const EfiGuid, _: u32, _: usize, _: *const c_void) -> EfiStatus {
        EFI_SUCCESS
    }

    #[test]
    fn runtime_services_accessor_handles_null() {
        let mut st: berry_efi::EfiSystemTable = unsafe { core::mem::zeroed() };
        st.runtime_services = core::ptr::null_mut();
        assert!(runtime_services(&st).is_none());
        let rs = EfiRuntimeServices {
            hdr: EfiTableHeader { signature: 0, revision: 0, header_size: 0, crc32: 0, reserved: 0 },
            get_time: core::ptr::null_mut(),
            set_time: core::ptr::null_mut(),
            get_wakeup_time: core::ptr::null_mut(),
            set_wakeup_time: core::ptr::null_mut(),
            set_virtual_address_map: core::ptr::null_mut(),
            convert_pointer: core::ptr::null_mut(),
            get_variable: stub_get_variable,
            get_next_variable_name: core::ptr::null_mut(),
            set_variable: stub_set_variable,
            get_next_high_monotonic_count: core::ptr::null_mut(),
            reset_system: core::ptr::null_mut(),
            update_capsule: core::ptr::null_mut(),
            query_capsule_capabilities: core::ptr::null_mut(),
            query_variable_info: core::ptr::null_mut(),
        };
        st.runtime_services = &rs as *const _ as *mut c_void;
        let got = runtime_services(&st).expect("非空即取到");
        assert_eq!(unsafe { (got.get_variable)(core::ptr::null(), &EFI_GLOBAL_VARIABLE_GUID, core::ptr::null_mut(), &mut 0, core::ptr::null_mut()) }, EFI_NOT_FOUND);
    }
}
