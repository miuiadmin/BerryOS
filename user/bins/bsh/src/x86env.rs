//! Environment message for x86 manifest commands (`x86-guest-env`): the shell's
//! export set is encoded exactly like the ARM64 spawn side (processargs v1.1
//! 消息二): `K=V\0` items, at most 16, at most 192 bytes including the NULs,
//! whole items dropped from the tail when they do not fit. The kernel hands
//! the blob to the child as its bootstrap second message and libc installs it
//! as `environ`.

/// Kernel `ENV_MAX` (arch/x86_64/src/bsh_start.rs) = processargs env cap.
pub const ENV_MAX: usize = 192;
/// libc installs at most 16 items (`io.rs` ENV_ITEMS).
pub const ENV_ITEMS: usize = 16;

pub fn blob(items: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items.iter().take(ENV_ITEMS) {
        if item.is_empty() || !item.contains(&b'=') || item.contains(&0) || out.len() + item.len() + 1 > ENV_MAX {
            continue; // whole-item truncation; no `=` or embedded NUL = not an assignment
        }
        out.extend_from_slice(item);
        out.push(0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_items_fit_or_drop_from_the_tail() {
        let long = format!("K={}", "x".repeat(188)).into_bytes(); // 190 bytes + NUL = the whole budget
        let encoded = blob(&[b"A=1", &long, b"B=2"]);
        assert_eq!(encoded, b"A=1\0B=2\0", "the 190-byte item does not fit beside the others; later items still do");
        assert_eq!(blob(&[&long, &long]).len(), 191, "the second 190-byte item does not fit in 192 bytes");
    }

    #[test]
    fn caps_items_and_rejects_non_assignments() {
        let many: Vec<Vec<u8>> = (0..20).map(|i| format!("V{i}=x").into_bytes()).collect();
        let refs: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
        assert_eq!(blob(&refs).iter().filter(|&&b| b == 0).count(), ENV_ITEMS);
        assert!(blob(&[b"NOEQ", b"", b"EM=B\0ED"]).is_empty());
        assert_eq!(blob(&[]), Vec::<u8>::new());
    }
}
