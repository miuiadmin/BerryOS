//! 仅 ktest 启动窗使用 UART0，IRQ 尚未开启（fw_cfg `opt/berry/debug-stub`=1 门；
//! 序号+CRC16 行适配的旧自检通道，语义自 2026-10 起不变）。运行期 RSP 调试靶
//! （显式 debug-gift + eng/userdebug 门控、软件 BRK/单步）在 `debug_target.rs`。
use berry_hal_aarch64::{timer, uart, uart_putc, uart_puts};
use berry_rspproto::{
    packet::put_hex,
    probe::{crc, Reply, Session, MAX_REQUEST},
};
use berry_trapface::debug::{DebugStopRecord, EC_BRK_AARCH64, EC_SW_STEP_CUR};

fn send(seq: u8, payload: &[u8]) {
    let mut raw = [0; DebugStopRecord::WIRE_LEN + 3];
    raw[0] = seq;
    let n = payload.len() + 1;
    raw[1..n].copy_from_slice(payload);
    let check = crc(&raw[..n]);
    raw[n..n + 2].copy_from_slice(&check.to_be_bytes());
    let mut encoded = [0; 2 * (DebugStopRecord::WIRE_LEN + 3)];
    let len = put_hex(&raw[..n + 2], &mut encoded).unwrap();
    uart_puts(b"DEBUG reply ");
    uart_puts(&encoded[..len]);
    uart_putc(b'\n');
}

pub(super) fn serve() {
    let mut target = Session::default();
    let mut wire = [0u8; MAX_REQUEST];
    let mut digits = 0usize;
    let start = timer::cntvct();
    let freq = timer::cntfrq();
    let mut last = start;
    uart_puts(b"DEBUG ready\n");
    // 断连或半包静默 3s 归还执行权；无效流量也不得拉长总窗口。
    loop {
        let now = timer::cntvct();
        if now.wrapping_sub(start) >= freq.saturating_mul(15)
            || now.wrapping_sub(last) >= freq.saturating_mul(3)
        {
            assert_eq!(target.disconnect(), 3);
            uart_puts(b"DEBUG recovered result=3\n");
            return;
        }
        if !uart::rx_has_byte() {
            core::hint::spin_loop();
            continue;
        }
        let b = uart::rx_read_byte();
        if b != b'\n' {
            if digits >= wire.len() * 2 {
                digits = wire.len() * 2 + 1;
                continue;
            }
            let Some(v) = char::from(b).to_digit(16) else {
                digits = wire.len() * 2 + 1;
                continue;
            };
            let slot = &mut wire[digits / 2];
            *slot = if digits % 2 == 0 {
                v as u8
            } else {
                (*slot << 4) | v as u8
            };
            digits += 1;
            continue;
        }
        let n = core::mem::take(&mut digits);
        let Some(reply) = (if n % 2 == 0 {
            target.request(&wire[..n / 2])
        } else {
            None
        }) else {
            uart_puts(b"DEBUG rejected\n");
            continue;
        };
        last = now;
        match reply {
            Reply::Ok => send(wire[0], b"OK"),
            Reply::Stopped(pc, hit) => {
                let ec = if hit { EC_BRK_AARCH64 } else { EC_SW_STEP_CUR };
                let stop = DebugStopRecord::from_trap(pc, 0, u64::from(ec) << 26, 0, false, [0; 8]);
                let mut buf = [0; DebugStopRecord::WIRE_LEN];
                stop.encode(&mut buf);
                assert_eq!(DebugStopRecord::decode(&buf), Some(stop));
                send(wire[0], &buf);
            }
            Reply::Exited(result) => {
                assert_eq!(result, 3);
                send(wire[0], b"W03");
                return;
            }
            Reply::Detached => {
                send(wire[0], b"OK");
                return;
            }
        }
    }
}
