//! settings_io —— settings 应用持久化面（M2 第 8 步：theme_io 单键
//! 前身（已并入本模块）升格为全键版；2026-12-03 起规范形与解析归
//! `berry-prefs`，这里只留读写文件）。
//!
//! 形态沿 launcher `layout_io.rs` 的 canonical 单簇原子写先例（本模块的
//! 单键前身即同形，已并入）：
//!
//! - FAT12 卷根 8.3 大写名单文件（`SETTINGS.CFG`；CWD 默认根）。v1 写面
//!   只认单段 8.3 大写名（fsmgr 写路由——小写/多段构造性落 RAM 树掉电
//!   丢，fat.rs「多段构造性走 RAM 树」）；`/cfg` 目录挂载是 v2 蓝图
//!   （FAT 子目录写面官方推迟项），v1 落点钉死卷根平面。
//! - 严格串行单 RPC 会话；**close 即 commit**（TRUNC 游标）。payload 恒
//!   ≤2048B 单簇（近原子；canonical 实值 ~90B）。
//! - 三约束沿袭：**缺席回默认不预写**（首 boot 常态）+ **坏件回默认并
//!   canonical 重写自愈** + **写失败非致命**（内存态照用，app 不死）。
//!   写失败的下 boot 结局注记：部分写截断件 = 前缀不完整 → parse None →
//!   heal 全键默认化（不是回跳上一次成功值——单簇覆写无旧版可回，文档
//!   化取舍）。
//! - 旧档迁移：`SETTINGS.JSN`（单键 dark 两形）在场而 CFG 缺席 → 读旧
//!   值组新形立即落盘（迁移期一两版后旧读面可删）。
//! - 旧两形（2026-11-29 之前的五键、之后的六键带时区分钟偏移）读得到
//!   就不算腐败：语言与地区补出厂默认，旧的分钟偏移经
//!   `berry_prefs::region_for_offset` 换成一个当下偏移相同的地区（时钟
//!   不跳），按新形立即重写。
//! - fs 礼物缺席（`fs_h()==0`）→ 默认态直返零 RPC（内存态，同前身）。
//!
//! 规范形、值域与解析（fail-closed 受控面）单源在 `berry-prefs`——启动器
//! init 读这个文件也走那一份，这里不再有第二份写法。

use berry_sdk::gui::session;
use berry_sdk::storage::{Storage, StorageErr};
use berry_prefs as prefs;
use berry_prefs::State;
use berry_ui::theme::Theme;

/// 卷根配置文件（8.3 大写——fsmgr 单 FAT 卷根；LAYOUT.JSN 同位）。
const PATH: &[u8] = b"SETTINGS.CFG\0";

/// 旧档（单键前身形态；迁移读取面——迁完一两版可删）。
const PATH_LEGACY: &[u8] = b"SETTINGS.JSN\0";

/// 单簇帽（FAT12 2048B）。
const BYTES_MAX: usize = 2048;

/// 现在的 UTC 时刻（秒）：给旧档迁移找地区用。实时钟不在场（没有
/// `opt/berry/rtc`）取一个冬天的定值——偏移按标准时算，够用。
fn now_unix() -> i64 {
    let t = session::realtime_ns();
    if t == 0 {
        return 1_768_435_200; // 2026-01-15T00:00:00Z
    }
    t as i64
}

enum ReadOutcome {
    Absent,
    Bytes(Vec<u8>),
    Oversize,
    Failed(StorageErr),
}

/// 整读（经 SDK `Storage::read_all`，帽 `BYTES_MAX`）：缺席 / 字节 / 超帽 / 失败四态。
fn read_at(path: &[u8]) -> ReadOutcome {
    match Storage::read_all(path, BYTES_MAX) {
        Ok(v) => ReadOutcome::Bytes(v),
        Err(StorageErr::NotFound) => ReadOutcome::Absent,
        Err(StorageErr::TooLarge) => ReadOutcome::Oversize,
        Err(e) => ReadOutcome::Failed(e),
    }
}

fn legacy_dark() -> Option<bool> {
    match read_at(PATH_LEGACY) {
        ReadOutcome::Bytes(b) => match b.as_slice() {
            b"{\"dark\":0}" => Some(false),
            b"{\"dark\":1}" => Some(true),
            _ => None, // 旧档腐败——视同缺席，走默认
        },
        _ => None,
    }
}

/// 启动装载（main 单次调用）：三约束收口 + 两代旧档迁移。
pub fn load() -> State {
    if !Storage::available() {
        return State::default_state();
    }
    match read_at(PATH) {
        ReadOutcome::Absent => match legacy_dark() {
            // 旧 JSN 在场：dark 键迁移进新形并立即落盘（其余键默认）。
            Some(dark) => {
                let st = State { dark, ..State::default_state() };
                save(&st);
                st
            }
            None => State::default_state(), // 首 boot 常态：默认不预写
        },
        ReadOutcome::Oversize => heal(Some(format!("too big >{BYTES_MAX}"))),
        ReadOutcome::Failed(e) => {
            // I/O 面 unhealthy：回默认不重写（heal 写会再撞同错）。
            eprintln!("settings: read {e:?} -- default");
            State::default_state()
        }
        ReadOutcome::Bytes(b) => match prefs::parse(&b) {
            Some(st) => st,
            // 旧两形：读得出就不算腐败——语言与地区补默认，旧的分钟偏移换成一个
            // 偏移相同的地区，按新形重写，不惊动用户。
            None => match prefs::parse_legacy(&b) {
                Some((mut st, tz)) => {
                    if let Some(r) = tz.and_then(|tz| prefs::region_for_offset(tz, now_unix())) {
                        st.region = r;
                    }
                    eprintln!("settings: old form -- rewrite");
                    save(&st);
                    st
                }
                None => heal(None),
            },
        },
    }
}

/// 坏件自愈：默认态 + canonical 重写（下一 boot 起可读；写失败非致命）。
fn heal(why: Option<String>) -> State {
    if let Some(w) = why {
        eprintln!("settings: {w} -- default");
    } else {
        eprintln!("settings: file corrupt -- rewrite");
    }
    let st = State::default_state();
    save(&st);
    st
}

/// 换值落盘（run 事件臂消费）：canonical 覆写 + close=commit；fs 缺席
/// 静默跳过；失败非致命（内存态照用，常驻纪律）。
pub fn save(st: &State) {
    if !Storage::available() {
        return;
    }
    if let Err(e) = put_file(&prefs::canonical(st)) {
        eprintln!("settings: write {e:?}");
    }
}

/// 主题档便捷面（main 的 theme 消费同源——不改 run 臂的 Theme 语义）。
pub fn theme_of(st: &State) -> Theme {
    if st.dark {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// 全量写（open(O_WRONLY|O_CREAT) → write 循环 → close=commit；前身
/// 同款，部分写失败仍 close 部分提交——文档化取舍）。
/// 整写（经 SDK `Storage::write_all`）。
fn put_file(data: &[u8]) -> Result<(), StorageErr> {
    Storage::write_all(PATH, data)
}
