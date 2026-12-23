use berry_confont::vt::{bitmap, Cell, Pen, Terminal, WIDE_TAIL};

fn render(cols: usize, rows: usize, chunks: &[&[u8]]) -> Vec<Cell> {
    let pen = Pen::default();
    let mut t = Terminal::new(cols, rows, pen, false).unwrap();
    let mut cells = vec![pen.cell(0); cols * rows];
    for bytes in chunks {
        t.write(&mut cells, bytes, |i, cell| {
            assert!(i < cols * rows);
            assert_ne!(cell[0], WIDE_TAIL);
            if berry_confont::width_of(cell[0]) == 2 {
                assert!(i % cols + 1 < cols);
            }
        });
        for (i, c) in cells.iter().enumerate() {
            let continued = i % cols > 0 && berry_confont::width_of(cells[i - 1][0]) == 2;
            assert_eq!(continued, c[0] == WIDE_TAIL, "bad pair at {i}");
        }
    }
    cells
}

fn text(cols: usize, rows: usize, bytes: &[u8]) -> String {
    let one = render(cols, rows, &[bytes]);
    assert_eq!(
        one,
        render(cols, rows, &bytes.chunks(1).collect::<Vec<_>>())
    );
    one.iter()
        .map(|c| match c[0] {
            0 => '.',
            WIDE_TAIL => '~',
            cp => char::from_u32(cp).unwrap(),
        })
        .collect()
}

#[test]
fn margin_edit_and_restore() {
    assert_eq!(text(4, 2, b"abcd\nZ"), "abcdZ...");
    assert_eq!(text(4, 2, b"abcd\x08!\rZ"), "Zbc!....");
    assert_eq!(text(4, 2, "abc中".as_bytes()), "abc.中~..");
    assert_eq!(text(4, 2, "中文\x1b[1;2H台".as_bytes()), ".台~.....");
    assert_eq!(text(4, 2, "中文\x1b[1;2H\x1b[X".as_bytes()), "..文~....");
    assert_eq!(text(4, 2, "中文\x1b[1;3H\x1b[K".as_bytes()), "中~......");
    assert_eq!(text(4, 2, b"A\x1b7\x1b[2;4HX\x1b8B"), "AB.....X");
    assert_eq!(text(4, 2, b"ab\x1b[s\x1b[2J\x1b[uZ"), "..Z.....");
    assert_eq!(text(4, 2, b"ab\x1b[999;999HY\x0cZ"), "Z.......");
}

#[test]
fn region_insert_delete_and_reverse_index() {
    let draw = |suffix: &str| text(2, 4, format!("a\nb\nc\nd\x1b[2;3r{suffix}").as_bytes());
    assert_eq!(draw("\x1b[S"), "a.c...d.");
    assert_eq!(draw("\x1b[T"), "a...b.d.");
    assert_eq!(draw("\x1b[2;1H\x1bMZ"), "a.Z.b.d.");
    assert_eq!(draw("\x1b[2;1H\x1b[L"), "a...b.d.");
    assert_eq!(draw("\x1b[2;1H\x1b[M"), "a.c...d.");
    assert_eq!(draw("\x1b[3;2H\x1bDZ"), "a.c..Zd.");
    assert_eq!(draw("\x1b[9999999999999999S"), "a.....d.");
}

#[test]
fn streaming_color_and_discard() {
    let bytes = "\x1b[1;31;44mA\x1b[0;38;5;196mB\x1b[38;2;10;20;30;4m中\x1b[7mD\x1b[0mE".as_bytes();
    let c = render(6, 1, &[bytes]);
    for cut in 0..bytes.len() {
        assert_eq!(c, render(6, 1, &[&bytes[..cut], &bytes[cut..]]));
    }
    assert_eq!(c[0], [65, 0xff5555, 0x0000aa]);
    assert_eq!(c[1], [66, 0xff0000, 0]);
    assert_eq!(c[2][1], 0x0a141e);
    assert_eq!(&bitmap(c[2], &mut [0; 32]).unwrap()[28..30], &[255, 255]);
    assert!(bitmap(c[3], &mut [0; 32]).is_none());
    assert_eq!(c[4][2] & 0xffffff, 0x0a141e);
    assert_eq!(c[5], [69, 0xaaaaaa, 0]);
    assert_eq!(
        text(4, 1, b"A\x1b[123456789012345678901234567890mB"),
        "AB.."
    );
    assert_eq!(text(4, 1, b"A\x1b[3\x1b[2KB"), ".B..");
}
