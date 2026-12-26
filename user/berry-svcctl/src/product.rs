//! A single boot snapshot. The compact transport omits labels to fit alongside
//! BERRY_PROD_FORM in processargs v1.1. Neither reader makes policy decisions.

pub const ENV: &[u8] = b"BERRY_READY=";
pub const PREFIX: &[u8] = b"READY_DIAG ";
const KEYS: [&[u8]; 14] = [
    b"state", b"product", b"board", b"reason", b"target", b"cap", b"policy", b"detail",
    b"form", b"screen", b"gpu", b"appd", b"launcher", b"net",
];

pub fn identity(value: &str) -> Option<(&str, &str)> {
    let mut fields = value.split(' ');
    let mut board = None;
    let mut form = None;
    for key in KEYS {
        let field = fields.next()?;
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_graphic() && b != b'=') {
            return None;
        }
        match key {
            b"form" => form = Some(field),
            b"board" => board = Some(field),
            _ => {}
        }
    }
    fields.next().is_none().then_some((board?, form?))
}

pub fn pack(out: &mut [u8], fields: [&[u8]; 14]) -> Option<usize> {
    let mut n = ENV.len();
    out.get_mut(..n)?.copy_from_slice(ENV);
    for field in fields {
        if n != ENV.len() {
            *out.get_mut(n)? = b' ';
            n += 1;
        }
        out.get_mut(n..n + field.len())?.copy_from_slice(field);
        n += field.len();
    }
    Some(n)
}

/// Render one complete, newline-terminated record or fail without truncation.
pub fn render(value: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut fields = value.split(|&b| b == b' ');
    let mut n = 0;
    for key in KEYS {
        let field = fields.next()?;
        if field.is_empty() || !field.iter().all(|b| b.is_ascii_graphic() && *b != b'=') {
            return None;
        }
        for part in [key, b"=", field, b" "] {
            out.get_mut(n..n + part.len())?.copy_from_slice(part);
            n += part.len();
        }
    }
    out[n - 1] = b'\n';
    fields.next().is_none().then_some(n)
}
