//! Exercise the kernel's actual Mirror, including volatile stores, and the
//! non-GUI console service. Only the HAL address mapping is replaced here.
extern crate alloc;
extern crate self as berry_hal_aarch64;

#[path = "../../../../kernel/src/linear_console.rs"]
mod linear_console;

mod handoff {
    pub struct GopInfo {
        pub fb_pa: u64,
        pub width: u32,
        pub height: u32,
        pub stride: u32,
        pub format: u32,
    }
}

const WIDTH: usize = 320;
const PITCH: usize = WIDTH + 3;
const H: usize = 192;
const PAD: u32 = 0xdead_beef;
pub const ALT_GOP_LEN: usize = PITCH * H * 4;
pub fn alt_board() -> bool {
    true
}
pub fn gop_base() -> usize {
    0
}
thread_local! {
    static DISPLAY: std::cell::RefCell<Vec<u32>> = std::cell::RefCell::new(vec![PAD; PITCH * H]);
}
pub struct HostBase;
pub const KERNEL_VA_BASE: HostBase = HostBase;
impl std::ops::Add<usize> for HostBase {
    type Output = *mut u32;
    fn add(self, offset: usize) -> Self::Output {
        assert_eq!(offset, 0);
        DISPLAY.with(|pixels| pixels.borrow_mut().as_mut_ptr())
    }
}

#[test]
fn native_and_forwarded_pixels() {
    use berry_fbcon::render::PixelFormat;
    // A single test owns the boot-time MODE global. Both GOP byte orders.
    for (format, fmt, red) in [
        (1, PixelFormat::Rgbx, 0xaa0000),
        (0, PixelFormat::Bgrx, 0xaa),
    ] {
        linear_console::configure(handoff::GopInfo {
            fb_pa: 0,
            format,
            width: WIDTH as u32,
            height: H as u32,
            stride: PITCH as u32 * 4,
        });
        let mut mirror = linear_console::Mirror::take().unwrap();
        assert!(linear_console::Mirror::take().is_none());
        let mut stream = guifbd::ConsoleText::default();
        let mut fb = vec![0; PITCH * H * 4];
        let mut con = guifbd::console(&mut fb, WIDTH, H, PITCH * 4, fmt).unwrap();
        let mut send = |s: &str| {
            for byte in s.bytes() {
                mirror.write(&[byte]);
                stream.write(&mut con, &[byte], (238, 238, 238), (0, 0, 0));
            }
        };
        send("\x1b[?25l中文控制台");
        // Every bit of both halves must match the original bitmap. Verify
        // again after moving over the tail with a visible cursor and hiding it.
        let check = || {
            DISPLAY.with(|pixels| {
                let pixels = pixels.borrow();
                for (i, c) in "中文控制台".chars().enumerate() {
                    let bits = berry_confont::wide(c as u32).unwrap();
                    for y in 0..16 {
                        for x in 0..16 {
                            let ink = bits[2 * y + x / 8] & (128 >> (x % 8)) != 0;
                            assert_eq!(
                                pixels[y * PITCH + i * 16 + x],
                                if ink { 0xeeeeee } else { 0 },
                                "{c} {x},{y}"
                            );
                        }
                    }
                }
            })
        };
        check();
        send("\x1b[1;2H\x1b[?25h\x1b[?25l");
        check();
        send("\x1b[2J\x1b[HA\rB\tC\x08D\x1b[31mF\x1b[0m\n");
        send("中\x1b[DZ\x1b[3;40H文\x1b[5;1H分\x1b[D\x1b[X");
        send("\x1b[11;1H中文\x1b[8;12r\x1b[S\x1b[r");
        DISPLAY.with(|pixels| {
            let pixels = pixels.borrow();
            for y in 0..H {
                for x in 0..PITCH {
                    let i = y * PITCH + x;
                    if x >= WIDTH {
                        assert_eq!(pixels[i], PAD);
                        assert_eq!(&fb[4 * i..4 * i + 4], &[0; 4]);
                        continue;
                    }
                    assert_eq!(&fb[4 * i..4 * i + 4], &pixels[i].to_le_bytes(), "{x},{y}");
                    let (glyph, dx, fg): (&[u8], _, _) = match (y / 16, x / 8) {
                        (0, 0) => (berry_confont::ascii(b'B').unwrap(), x, 0xeeeeee),
                        (0, 8) => (berry_confont::ascii(b'D').unwrap(), x % 8, 0xeeeeee),
                        (0, 9) => (berry_confont::ascii(b'F').unwrap(), x % 8, red),
                        (1, 1) => (berry_confont::ascii(b'Z').unwrap(), x % 8, 0xeeeeee),
                        (3, 0 | 1) | (9, 2 | 3) => {
                            (berry_confont::wide('文' as u32).unwrap(), x % 16, 0xeeeeee)
                        }
                        (9, 0 | 1) => (berry_confont::wide('中' as u32).unwrap(), x, 0xeeeeee),
                        _ => (&[0; 16], 0, 0),
                    };
                    let ink = glyph[y % 16 * (glyph.len() / 16) + dx / 8] & (128 >> (dx % 8)) != 0;
                    assert_eq!(
                        pixels[i],
                        if ink { fg } else { 0 },
                        "GOP {format} ({x},{y})"
                    );
                }
            }
        });
    }
}
