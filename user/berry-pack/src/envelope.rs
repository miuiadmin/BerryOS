//! 零知识信封布局与文件名长度填充（backup-sync 契约二条款 2——「严格零知识
//! 边界」的首刀）。**草案 v1、非冻结面**：字段布局与长度分档由首刀定、落了
//! 决策行；接上真原语或对端实现时可以改。
//!
//! ## 信封布局（字节）
//!
//! ```text
//! 偏移     长度  字段
//! 0        32    密文块随机 ID（调用方给的随机字节——日后是 Keyed-BLAKE3 的输出宽度）
//! 32       24    nonce（XChaCha20 的 nonce 宽度）
//! 56       n     密文（长 = 明文长）
//! 56 + n   16    认证标签（Poly1305 的标签宽度）
//! ```
//!
//! 对外只有这四个字段（[`Parts`]）：没有明文路径、应用包名或时间戳——目录
//! 结构树与应用清单的序列化结果同文件内容一样是「明文」，走同一信封。路
//! 径、名字一类的元数据先做长度填充（[`pad`]）再进明文，大小于是只以桶值
//! 外露。
//!
//! 认证加密以注入的 [`Aead`]（`seal`、`open` 两口）出现，本模块不含密码原
//! 语。头部 56 字节是附加认证数据（AAD）：换掉 ID 或 nonce 的对象 `open`
//! 不过。
//!
//! ID 与 nonce 都由调用方给：同一把钥匙下 nonce 不得重用（认证加密的通
//! 则），本模块不查、也查不了。
//!
//! ## 长度分档
//!
//! 填充后的长度取桶：16 起步翻倍到 1024（16 / 32 / 64 / 128 / 256 / 512 /
//! 1024，共 7 档），超出拒。填充用 ISO/IEC 7816-4 的形：原文后补一个
//! `0x80` 再补零到桶长——任意字节串都无歧义，空串也有填充。

/// 密文块随机 ID 的长度。
pub const ID_LEN: usize = 32;

/// nonce 的长度。
pub const NONCE_LEN: usize = 24;

/// 认证标签的长度。
pub const TAG_LEN: usize = 16;

/// 信封头（ID + nonce）的长度，也是附加认证数据的长度。
pub const HEADER_LEN: usize = ID_LEN + NONCE_LEN;

/// 空明文的密文对象长度：再短就不是信封。
pub const MIN_SEALED_LEN: usize = HEADER_LEN + TAG_LEN;

/// 长度分档：填充后的长度只取这些值。
pub const BUCKETS: [usize; 7] = [16, 32, 64, 128, 256, 512, 1024];

/// 注入的认证加密原语（`seal`、`open` 两口）。本模块不含原语，测试用替身。
pub trait Aead {
    /// 原语自己的错（认证不过等）。
    type Error;

    /// 加密并认证。`out` 的长恰是明文长加 [`TAG_LEN`]：前段收密文，尾段收
    /// 标签。`nonce` 与 `aad` 只参与认证与加密，不写进 `out`。
    fn seal(
        &mut self,
        nonce: &[u8],
        aad: &[u8],
        plaintext: &[u8],
        out: &mut [u8],
    ) -> Result<(), Self::Error>;

    /// 认证并解密。`sealed` = 密文 ‖ 标签，`out` 的长恰是密文长。认证不过
    /// 就不写 `out`。
    fn open(
        &mut self,
        nonce: &[u8],
        aad: &[u8],
        sealed: &[u8],
        out: &mut [u8],
    ) -> Result<(), Self::Error>;
}

/// 信封面出的错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeErr<E> {
    /// 对象不够一个空信封。
    Truncated,
    /// 明文长到总长溢出 usize。
    TooLarge,
    /// 调用方给的缓冲不够。
    BufferTooSmall { needed: usize, have: usize },
    /// 认证加密原语报错（认证不过等）。
    Aead(E),
}

/// 一个密文对象的四个对外字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts<'a> {
    /// 密文块随机 ID。
    pub id: &'a [u8; ID_LEN],
    /// nonce。
    pub nonce: &'a [u8; NONCE_LEN],
    /// 密文。
    pub ciphertext: &'a [u8],
    /// 认证标签。
    pub tag: &'a [u8],
}

/// 明文长 `plaintext_len` 的密文对象总长；溢出时 None。
pub const fn sealed_len(plaintext_len: usize) -> Option<usize> {
    plaintext_len.checked_add(MIN_SEALED_LEN)
}

/// 把一个密文对象拆成四个对外字段。不够一个空信封就是 None。
pub fn parse(object: &[u8]) -> Option<Parts<'_>> {
    if object.len() < MIN_SEALED_LEN {
        return None;
    }
    let (id, rest) = object.split_at(ID_LEN);
    let (nonce, rest) = rest.split_at(NONCE_LEN);
    let (ciphertext, tag) = rest.split_at(rest.len() - TAG_LEN);
    Some(Parts {
        id: <&[u8; ID_LEN]>::try_from(id).unwrap(),
        nonce: <&[u8; NONCE_LEN]>::try_from(nonce).unwrap(),
        ciphertext,
        tag,
    })
}

/// 封信封：`out` 里落下 `[ID 32][nonce 24][密文 n][标签 16]`，头部 56 字节
/// 作为附加认证数据。缓冲不够就不动 `out`；原语报错时 `out` 的密文段内容
/// 未定义。返回总长。
pub fn seal<E>(
    aead: &mut impl Aead<Error = E>,
    id: &[u8; ID_LEN],
    nonce: &[u8; NONCE_LEN],
    plaintext: &[u8],
    out: &mut [u8],
) -> Result<usize, EnvelopeErr<E>> {
    let need = sealed_len(plaintext.len()).ok_or(EnvelopeErr::TooLarge)?;
    if out.len() < need {
        return Err(EnvelopeErr::BufferTooSmall {
            needed: need,
            have: out.len(),
        });
    }
    let mut header = [0u8; HEADER_LEN];
    header[..ID_LEN].copy_from_slice(id);
    header[ID_LEN..].copy_from_slice(nonce);
    aead.seal(nonce, &header, plaintext, &mut out[HEADER_LEN..need])
        .map_err(EnvelopeErr::Aead)?;
    out[..HEADER_LEN].copy_from_slice(&header);
    Ok(need)
}

/// 拆信封：核对长度、认证、解密，明文写进 `out` 的开头；返回对象的 ID 与
/// 明文长。截断、缓冲不够、认证不过都是错，且这三种错下 `out` 不动。
pub fn open<'a, E>(
    aead: &mut impl Aead<Error = E>,
    object: &'a [u8],
    out: &mut [u8],
) -> Result<(&'a [u8; ID_LEN], usize), EnvelopeErr<E>> {
    let parts = parse(object).ok_or(EnvelopeErr::Truncated)?;
    let n = parts.ciphertext.len();
    if out.len() < n {
        return Err(EnvelopeErr::BufferTooSmall {
            needed: n,
            have: out.len(),
        });
    }
    aead.open(parts.nonce, &object[..HEADER_LEN], &object[HEADER_LEN..], &mut out[..n])
        .map_err(EnvelopeErr::Aead)?;
    Ok((parts.id, n))
}

/// 填充面出的错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadErr {
    /// 原文长到最大的桶也装不下。
    TooLong { len: usize },
    /// 调用方给的缓冲不够。
    BufferTooSmall { needed: usize, have: usize },
    /// 解填充时的形错：长度不是桶值、没有填充标记、标记之后不是零，或原文
    /// 本该落进更小的桶。
    BadPadding,
}

/// 原文长 `len` 填充后的长度：加一个标记字节，取最小的装得下的桶。
pub fn padded_len(len: usize) -> Result<usize, PadErr> {
    let unit = len.checked_add(1).ok_or(PadErr::TooLong { len })?;
    BUCKETS
        .iter()
        .copied()
        .find(|b| *b >= unit)
        .ok_or(PadErr::TooLong { len })
}

/// 把 `src` 填充进 `out` 的开头（原文、一个 `0x80`、零到桶长），返回填充后
/// 的长度。`out` 多出来的尾巴不动。
pub fn pad(src: &[u8], out: &mut [u8]) -> Result<usize, PadErr> {
    let n = padded_len(src.len())?;
    if out.len() < n {
        return Err(PadErr::BufferTooSmall {
            needed: n,
            have: out.len(),
        });
    }
    out[..src.len()].copy_from_slice(src);
    out[src.len()] = 0x80;
    out[src.len() + 1..n].fill(0);
    Ok(n)
}

/// 从填充单元里取回原文。只认规范形：长度恰是桶值，最后一个非零字节是标
/// 记，且原文没有落进本可以更小的桶。
pub fn unpad(unit: &[u8]) -> Result<&[u8], PadErr> {
    if !BUCKETS.contains(&unit.len()) {
        return Err(PadErr::BadPadding);
    }
    let m = unit.iter().rposition(|&b| b != 0).ok_or(PadErr::BadPadding)?;
    if unit[m] != 0x80 || BUCKETS.iter().any(|b| *b > m && *b < unit.len()) {
        return Err(PadErr::BadPadding);
    }
    Ok(&unit[..m])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &[u8] = b"/app/data/com.example.app/files/db/notes.sqlite";
    const PACKAGE: &[u8] = b"com.example.app";
    const NAME: &[u8] = b"\xe7\x85\xa7\xe7\x89\x87 2026-12-08 01.02.03.jpg";

    fn splitmix64(mut x: u64) -> u64 {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    fn sample(len: usize, seed: u64) -> Vec<u8> {
        let mut v = Vec::with_capacity(len);
        while v.len() < len {
            v.extend_from_slice(&splitmix64(seed.wrapping_add(v.len() as u64)).to_le_bytes());
        }
        v.truncate(len);
        v
    }

    /// 测试替身：密钥流异或加一段混合出来的校验标签——不是密码学，只用来验
    /// 布局与错误面。
    #[derive(Clone, Copy)]
    struct Xor(u64);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TestErr {
        BadLength,
        AuthFailed,
    }

    fn mix(mut h: u64, bytes: &[u8]) -> u64 {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }

    impl Xor {
        fn seed(&self, nonce: &[u8], aad: &[u8]) -> u64 {
            mix(self.0 ^ 0xC0FF_EE00, nonce) ^ mix(1, aad)
        }

        fn tag(&self, nonce: &[u8], aad: &[u8], ct: &[u8]) -> [u8; 16] {
            let h = mix(mix(mix(self.0, nonce), aad), ct);
            let mut t = [0u8; TAG_LEN];
            t[..8].copy_from_slice(&splitmix64(h ^ 0xA5A5_A5A5_A5A5_A5A5).to_le_bytes());
            t[8..].copy_from_slice(&splitmix64(h ^ 0x5A5A_5A5A_5A5A_5A5A).to_le_bytes());
            t
        }
    }

    impl Aead for Xor {
        type Error = TestErr;

        fn seal(
            &mut self,
            nonce: &[u8],
            aad: &[u8],
            plaintext: &[u8],
            out: &mut [u8],
        ) -> Result<(), TestErr> {
            if out.len() != plaintext.len() + TAG_LEN {
                return Err(TestErr::BadLength);
            }
            let (ct, tag) = out.split_at_mut(plaintext.len());
            let mut s = self.seed(nonce, aad);
            for (c, &p) in ct.iter_mut().zip(plaintext) {
                s = splitmix64(s);
                *c = p ^ (s as u8);
            }
            tag.copy_from_slice(&self.tag(nonce, aad, ct));
            Ok(())
        }

        fn open(
            &mut self,
            nonce: &[u8],
            aad: &[u8],
            sealed: &[u8],
            out: &mut [u8],
        ) -> Result<(), TestErr> {
            if sealed.len() < TAG_LEN || out.len() != sealed.len() - TAG_LEN {
                return Err(TestErr::BadLength);
            }
            let (ct, tag) = sealed.split_at(sealed.len() - TAG_LEN);
            // 认证不过就不碰 out。
            if self.tag(nonce, aad, ct)[..] != tag[..] {
                return Err(TestErr::AuthFailed);
            }
            let mut s = self.seed(nonce, aad);
            for (o, &c) in out.iter_mut().zip(ct) {
                s = splitmix64(s);
                *o = c ^ (s as u8);
            }
            Ok(())
        }
    }

    /// 记下原语看到的 nonce 与附加认证数据的替身。
    struct Spy {
        nonce_len: usize,
        aad: Vec<u8>,
    }

    impl Aead for Spy {
        type Error = TestErr;
        fn seal(&mut self, nonce: &[u8], aad: &[u8], _: &[u8], _: &mut [u8]) -> Result<(), TestErr> {
            self.nonce_len = nonce.len();
            self.aad = aad.to_vec();
            Ok(())
        }
        fn open(&mut self, nonce: &[u8], aad: &[u8], _: &[u8], _: &mut [u8]) -> Result<(), TestErr> {
            self.nonce_len = nonce.len();
            self.aad = aad.to_vec();
            Ok(())
        }
    }

    /// 永远报错的替身。
    struct AlwaysFail;

    impl Aead for AlwaysFail {
        type Error = TestErr;
        fn seal(&mut self, _: &[u8], _: &[u8], _: &[u8], _: &mut [u8]) -> Result<(), TestErr> {
            Err(TestErr::BadLength)
        }
        fn open(&mut self, _: &[u8], _: &[u8], _: &[u8], _: &mut [u8]) -> Result<(), TestErr> {
            Err(TestErr::AuthFailed)
        }
    }

    #[test]
    fn sizes_are_as_documented() {
        assert_eq!((ID_LEN, NONCE_LEN, TAG_LEN), (32, 24, 16));
        assert_eq!(HEADER_LEN, 56);
        assert_eq!(MIN_SEALED_LEN, 72);
        assert_eq!(sealed_len(0), Some(72));
        assert_eq!(sealed_len(1000), Some(1072));
        assert_eq!(sealed_len(usize::MAX), None);
        assert_eq!(sealed_len(usize::MAX - MIN_SEALED_LEN), Some(usize::MAX));
        assert_eq!(sealed_len(usize::MAX - MIN_SEALED_LEN + 1), None);
        assert_eq!(BUCKETS, [16, 32, 64, 128, 256, 512, 1024]);
    }

    #[test]
    fn layout_round_trips() {
        let key = 0x51A1_0001u64;
        for (i, &n) in [0usize, 1, 15, 16, 17, 55, 56, 71, 72, 100, 1024, 4096].iter().enumerate() {
            let id = [i as u8 + 1; ID_LEN];
            let nonce = sample(NONCE_LEN, 0x100 + i as u64);
            let mut nonce_arr = [0u8; NONCE_LEN];
            nonce_arr.copy_from_slice(&nonce);
            let plaintext = sample(n, 0x200 + i as u64);
            let need = sealed_len(n).unwrap();
            // 缓冲恰好的长度。
            let mut object = vec![0xAAu8; need];
            assert_eq!(seal(&mut Xor(key), &id, &nonce_arr, &plaintext, &mut object), Ok(need));
            assert_eq!(&object[..ID_LEN], &id[..]);
            assert_eq!(&object[ID_LEN..HEADER_LEN], &nonce_arr[..]);
            let parts = parse(&object).unwrap();
            assert_eq!(parts.id, &id);
            assert_eq!(parts.nonce, &nonce_arr);
            assert_eq!(parts.ciphertext.len(), n);
            assert_eq!(parts.tag.len(), TAG_LEN);
            assert_eq!(parts.ciphertext, &object[HEADER_LEN..need - TAG_LEN]);
            assert_eq!(parts.tag, &object[need - TAG_LEN..]);
            if n > 0 {
                assert_ne!(parts.ciphertext, &plaintext[..], "密文不等于明文");
            }
            let mut out = vec![0x5Au8; n];
            let (got_id, got_n) = open(&mut Xor(key), &object, &mut out).unwrap();
            assert_eq!((got_id, got_n), (&id, n));
            assert_eq!(out, plaintext);
            // 缓冲更长：尾巴不动。
            let mut big = vec![0xAAu8; need + 37];
            assert_eq!(seal(&mut Xor(key), &id, &nonce_arr, &plaintext, &mut big), Ok(need));
            assert_eq!(&big[..need], &object[..]);
            assert!(big[need..].iter().all(|&b| b == 0xAA));
            let mut big_out = vec![0x5Au8; n + 37];
            assert_eq!(open(&mut Xor(key), &object, &mut big_out), Ok((&id, n)));
            assert_eq!(&big_out[..n], &plaintext[..]);
            assert!(big_out[n..].iter().all(|&b| b == 0x5A));
            // 换一把钥匙就打不开。
            assert_eq!(
                open(&mut Xor(key ^ 1), &object, &mut vec![0u8; n]).unwrap_err(),
                EnvelopeErr::Aead(TestErr::AuthFailed)
            );
        }
    }

    /// 原语看到的就是布局里的 nonce 与整段信封头。
    #[test]
    fn the_primitive_sees_the_nonce_and_the_whole_header_as_aad() {
        let id = [7u8; ID_LEN];
        let nonce = [9u8; NONCE_LEN];
        let plaintext = b"payload";
        let need = sealed_len(plaintext.len()).unwrap();
        let mut object = vec![0u8; need];
        seal(&mut Xor(1), &id, &nonce, plaintext, &mut object).unwrap();
        let mut spy = Spy { nonce_len: 0, aad: Vec::new() };
        seal(&mut spy, &id, &nonce, plaintext, &mut vec![0u8; need]).unwrap();
        assert_eq!(spy.nonce_len, NONCE_LEN);
        assert_eq!(spy.aad, object[..HEADER_LEN].to_vec());
        assert_eq!(&spy.aad[..ID_LEN], &id[..]);
        assert_eq!(&spy.aad[ID_LEN..], &nonce[..]);
        let mut out = vec![0u8; plaintext.len()];
        open(&mut spy, &object, &mut out).unwrap();
        assert_eq!(spy.nonce_len, NONCE_LEN);
        assert_eq!(spy.aad, object[..HEADER_LEN].to_vec());
    }

    /// 对外字段穷举：一个密文对象逐字节只属于 ID、nonce、密文、标签四者之一；
    /// 明文里的路径、包名、文件名、时间戳在对象里一处也找不到；同桶内不同
    /// 真实长度的明文，对象一样长（验收标准 2 的宿主侧形态）。
    #[test]
    fn external_fields_are_exactly_id_nonce_ciphertext_and_tag() {
        let key = 0x51A1_0002u64;
        let id = sample(ID_LEN, 0x1D);
        let mut id_arr = [0u8; ID_LEN];
        id_arr.copy_from_slice(&id);
        let nonce = sample(NONCE_LEN, 0x20CE);
        let mut nonce_arr = [0u8; NONCE_LEN];
        nonce_arr.copy_from_slice(&nonce);
        // 一条文件记录：种类字节 ‖ 填充后的路径 ‖ 填充后的包名 ‖ 填充后的文件名 ‖ 时间戳。
        let stamp = 1_733_700_000u64;
        let mut record = vec![0x01];
        let mut slot = [0u8; 1024];
        for field in [PATH, PACKAGE, NAME] {
            let n = pad(field, &mut slot).unwrap();
            record.extend_from_slice(&slot[..n]);
        }
        record.extend_from_slice(&stamp.to_le_bytes());
        let needles: [&[u8]; 8] = [
            PATH,
            b"/app/data/",
            PACKAGE,
            b"example",
            NAME,
            b".jpg",
            &stamp.to_le_bytes(),
            b"2026-12-08",
        ];
        let need = sealed_len(record.len()).unwrap();
        let mut object = vec![0u8; need];
        seal(&mut Xor(key), &id_arr, &nonce_arr, &record, &mut object).unwrap();
        // 四个字段拼起来恰好是整个对象，一处不多一处不少。
        let parts = parse(&object).unwrap();
        let mut joined = Vec::new();
        joined.extend_from_slice(parts.id);
        joined.extend_from_slice(parts.nonce);
        joined.extend_from_slice(parts.ciphertext);
        joined.extend_from_slice(parts.tag);
        assert_eq!(joined, object);
        assert_eq!(
            (parts.id.len(), parts.nonce.len(), parts.ciphertext.len(), parts.tag.len()),
            (ID_LEN, NONCE_LEN, record.len(), TAG_LEN)
        );
        // 明文元数据一处也找不到。
        for needle in needles {
            assert!(!needle.is_empty());
            assert!(
                !object.windows(needle.len()).any(|w| w == needle),
                "对象里找到了明文元数据 {:?}",
                String::from_utf8_lossy(needle)
            );
        }
        assert_ne!(object, record);
        // 对象长度只外露桶值：真实长度不同的两条记录落进同一个桶，对象一样长。
        let padded_record = {
            let mut slot = [0u8; 1024];
            pad(&record, &mut slot).unwrap();
            slot[..padded_len(record.len()).unwrap()].to_vec()
        };
        let same = sealed_len(padded_record.len()).unwrap();
        let mut a = vec![0u8; same];
        seal(&mut Xor(key), &id_arr, &nonce_arr, &padded_record, &mut a).unwrap();
        assert_eq!(a.len(), same);
        for other_len in [record.len() - 3, record.len() + 5, padded_record.len() - 1] {
            let other = sample(other_len, 0x77);
            assert_eq!(padded_len(other_len), Ok(padded_record.len()), "长 {other_len}");
            let mut slot = [0u8; 1024];
            let m = pad(&other, &mut slot).unwrap();
            assert_eq!(m, padded_record.len());
            let mut b = vec![0u8; sealed_len(m).unwrap()];
            seal(&mut Xor(key), &id_arr, &nonce_arr, &slot[..m], &mut b).unwrap();
            assert_eq!(b.len(), a.len());
            assert_eq!(parse(&b).unwrap().ciphertext.len(), parse(&a).unwrap().ciphertext.len());
            assert_ne!(a, b);
        }
    }

    #[test]
    fn padded_len_takes_the_smallest_bucket() {
        let table = [
            (0usize, 16usize),
            (1, 16),
            (14, 16),
            (15, 16),
            (16, 32),
            (30, 32),
            (31, 32),
            (32, 64),
            (63, 64),
            (64, 128),
            (127, 128),
            (128, 256),
            (255, 256),
            (256, 512),
            (511, 512),
            (512, 1024),
            (1022, 1024),
            (1023, 1024),
        ];
        for (len, want) in table {
            assert_eq!(padded_len(len), Ok(want), "长 {len}");
        }
        for len in [1024usize, 1025, 4096, usize::MAX] {
            assert_eq!(padded_len(len), Err(PadErr::TooLong { len }), "长 {len}");
        }
        // 单调不减。
        let mut prev = 0usize;
        for len in 0..1024 {
            let cur = padded_len(len).unwrap();
            assert!(cur >= prev, "长 {len}");
            prev = cur;
        }
    }

    #[test]
    fn pad_and_unpad_round_trip_and_reject_non_canonical_units() {
        let src = sample(2000, 0x300);
        for n in 0usize..=1023 {
            let want = padded_len(n).unwrap();
            let mut slot = [0xEEu8; 1024];
            assert_eq!(pad(&src[..n], &mut slot), Ok(want), "长 {n}");
            // 填充形：原文、0x80、零；桶后的尾巴不动。
            assert_eq!(&slot[..n], &src[..n]);
            assert_eq!(slot[n], 0x80);
            assert!(slot[n + 1..want].iter().all(|&b| b == 0));
            assert!(slot[want..].iter().all(|&b| b == 0xEE));
            assert_eq!(unpad(&slot[..want]), Ok(&src[..n]));
        }
        // 空串也有填充。
        let mut slot = [0u8; 16];
        assert_eq!(pad(b"", &mut slot), Ok(16));
        assert_eq!(&slot, &[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(unpad(&slot), Ok(&b""[..]));
        // 末字节恰是 0x80 的原文：标记另补一个，照样无歧义。
        assert_eq!(pad(&[0x80, 0x80], &mut slot), Ok(16));
        assert_eq!(unpad(&slot[..16]), Ok(&[0x80, 0x80][..]));
        // 缓冲不够：报需要的长度，缓冲不动。
        let mut small = [0xEEu8; 31];
        assert_eq!(
            pad(&src[..30], &mut small),
            Err(PadErr::BufferTooSmall { needed: 32, have: 31 })
        );
        assert!(small.iter().all(|&b| b == 0xEE));
        assert_eq!(pad(&src[..2000], &mut slot), Err(PadErr::TooLong { len: 2000 }));
        // 非规范形一律拒。
        let mut bad = [0u8; 16];
        assert_eq!(unpad(&bad), Err(PadErr::BadPadding), "全零：没有标记");
        bad = [0x41u8; 16];
        assert_eq!(unpad(&bad), Err(PadErr::BadPadding), "没有标记也没有零");
        assert_eq!(unpad(&[0x41, 0x80, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), Err(PadErr::BadPadding), "标记之后有非零");
        assert_eq!(unpad(&[0x41, 0x00, 0x80]), Err(PadErr::BadPadding), "长度不是桶值");
        assert_eq!(unpad(&[]), Err(PadErr::BadPadding));
        let mut big = [0u8; 1024];
        assert_eq!(pad(b"ab", &mut big), Ok(16));
        assert_eq!(unpad(&big), Err(PadErr::BadPadding), "原文本该落进更小的桶");
        // 桶内最长的原文（桶长减一）是规范形。
        assert_eq!(pad(&src[..1023], &mut big), Ok(1024));
        assert_eq!(unpad(&big), Ok(&src[..1023]));
        let mut mid = [0u8; 64];
        assert_eq!(pad(&src[..40], &mut mid), Ok(64));
        assert_eq!(unpad(&mid), Ok(&src[..40]));
        assert_eq!(pad(&src[..31], &mut mid), Ok(32));
        assert_eq!(unpad(&mid[..32]), Ok(&src[..31]));
        mid[32..].fill(0);
        assert_eq!(unpad(&mid), Err(PadErr::BadPadding), "32 的桶后面挂着零不是规范形");
    }

    /// 动对象的任何一个字节——ID、nonce、密文、标签——认证都不过，`out`
    /// 不动。
    #[test]
    fn tampered_objects_fail_to_open_without_touching_out() {
        let key = 0x51A1_0003u64;
        let id = [3u8; ID_LEN];
        let nonce = [4u8; NONCE_LEN];
        let plaintext = b"the quick brown fox jumps over the lazy dog";
        let mut object = vec![0u8; sealed_len(plaintext.len()).unwrap()];
        seal(&mut Xor(key), &id, &nonce, plaintext, &mut object).unwrap();
        let pristine = object.clone();
        let mut zones = [0usize; 4];
        for i in 0..object.len() {
            object[i] ^= 0x01;
            let mut out = vec![0x5Au8; plaintext.len()];
            assert_eq!(
                open(&mut Xor(key), &object, &mut out),
                Err(EnvelopeErr::Aead(TestErr::AuthFailed)),
                "位置 {i}"
            );
            assert!(out.iter().all(|&b| b == 0x5A), "认证不过时 out 不动（位置 {i}）");
            let zone = if i < ID_LEN {
                0
            } else if i < HEADER_LEN {
                1
            } else if i < object.len() - TAG_LEN {
                2
            } else {
                3
            };
            zones[zone] += 1;
            object[i] ^= 0x01;
        }
        assert_eq!(object, pristine);
        assert_eq!(zones, [ID_LEN as usize, NONCE_LEN as usize, plaintext.len(), TAG_LEN as usize]);
        // 截掉一段再接回去（长度没变、内容换了位）同样不过。
        let mut swapped = pristine.clone();
        swapped[HEADER_LEN..].rotate_left(3);
        assert_eq!(
            open(&mut Xor(key), &swapped, &mut vec![0u8; plaintext.len()]).unwrap_err(),
            EnvelopeErr::Aead(TestErr::AuthFailed)
        );
        // 两个对象互换头部（ID 与 nonce）也不过。
        let other_id = [5u8; ID_LEN];
        let mut other = vec![0u8; sealed_len(plaintext.len()).unwrap()];
        seal(&mut Xor(key), &other_id, &nonce, plaintext, &mut other).unwrap();
        let mut franken = other.clone();
        franken[..HEADER_LEN].copy_from_slice(&pristine[..HEADER_LEN]);
        assert_eq!(
            open(&mut Xor(key), &franken, &mut vec![0u8; plaintext.len()]).unwrap_err(),
            EnvelopeErr::Aead(TestErr::AuthFailed)
        );
    }

    /// 畸形对象零 panic：各种长度的全零、全一、伪随机对象，要么报截断、要
    /// 么报认证不过；缓冲不够时报需要的长度。
    #[test]
    fn malformed_objects_never_panic() {
        let key = 0x51A1_0004u64;
        let mut truncated = 0usize;
        for len in 0..=MIN_SEALED_LEN + 40 {
            for kind in 0..3 {
                let object: Vec<u8> = match kind {
                    0 => vec![0u8; len],
                    1 => vec![0xFFu8; len],
                    _ => sample(len, 0x900 + len as u64),
                };
                assert_eq!(parse(&object).is_none(), len < MIN_SEALED_LEN, "长 {len}");
                let mut out = vec![0x5Au8; len + 8];
                let r = open(&mut Xor(key), &object, &mut out);
                if len < MIN_SEALED_LEN {
                    truncated += 1;
                    assert_eq!(r.unwrap_err(), EnvelopeErr::Truncated, "长 {len}");
                } else {
                    assert_eq!(r.unwrap_err(), EnvelopeErr::Aead(TestErr::AuthFailed), "长 {len}");
                }
                assert!(out.iter().all(|&b| b == 0x5A));
            }
        }
        assert_eq!(truncated, 3 * MIN_SEALED_LEN);
        // 够长但缓冲太小。
        let plaintext = b"0123456789";
        let mut object = vec![0u8; sealed_len(plaintext.len()).unwrap()];
        seal(&mut Xor(key), &[1; ID_LEN], &[2; NONCE_LEN], plaintext, &mut object).unwrap();
        for have in 0..plaintext.len() {
            let mut out = vec![0x5Au8; have];
            assert_eq!(
                open(&mut Xor(key), &object, &mut out),
                Err(EnvelopeErr::BufferTooSmall { needed: plaintext.len(), have }),
                "缓冲 {have}"
            );
            assert!(out.iter().all(|&b| b == 0x5A));
        }
    }

    #[test]
    fn short_buffers_report_needed_and_leave_out_untouched() {
        let need = sealed_len(9).unwrap();
        let mut out = vec![0xEEu8; need - 1];
        assert_eq!(
            seal(&mut Xor(1), &[0; ID_LEN], &[0; NONCE_LEN], b"123456789", &mut out),
            Err(EnvelopeErr::BufferTooSmall { needed: need, have: need - 1 })
        );
        assert!(out.iter().all(|&b| b == 0xEE));
        // 原语的错原样透出来（seal 与 open 各一口）。
        assert_eq!(
            seal(&mut AlwaysFail, &[0; ID_LEN], &[0; NONCE_LEN], b"abc", &mut vec![0u8; sealed_len(3).unwrap()]).unwrap_err(),
            EnvelopeErr::Aead(TestErr::BadLength)
        );
        let mut object = vec![0u8; sealed_len(3).unwrap()];
        seal(&mut Xor(1), &[0; ID_LEN], &[0; NONCE_LEN], b"abc", &mut object).unwrap();
        assert_eq!(
            open(&mut AlwaysFail, &object, &mut vec![0u8; 3]).unwrap_err(),
            EnvelopeErr::Aead(TestErr::AuthFailed)
        );
    }

    /// 目录结构树与应用清单走同一信封：种类记在明文里，两条明文各自填充到桶
    /// 再封，对外长度只外露桶值；同一对口子原样取回。
    #[test]
    fn tree_and_manifest_share_the_envelope() {
        let key = 0x51A1_0005u64;
        let mut slot = [0u8; 1024];
        // 目录树节点：种类 0x10 ‖ 填充后的名字 ‖ 孩子数。
        let name = b"photos";
        let n = pad(name, &mut slot).unwrap();
        let mut tree_node = vec![0x10];
        tree_node.extend_from_slice(&slot[..n]);
        tree_node.extend_from_slice(&3u32.to_le_bytes());
        // 清单条目：种类 0x20 ‖ 填充后的包名 ‖ 填充后的名字 ‖ 版本号。
        let mut manifest = vec![0x20];
        for field in [PACKAGE, name] {
            let n = pad(field, &mut slot).unwrap();
            manifest.extend_from_slice(&slot[..n]);
        }
        manifest.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!((tree_node.len(), manifest.len()), (21, 37));
        let id = [0x10u8; ID_LEN];
        let nonce = [0x20u8; NONCE_LEN];
        let mut widths = Vec::new();
        let mut opened = Vec::new();
        for payload in [&tree_node, &manifest] {
            // 整条明文再做一次长度填充：对外只外露桶值。
            let unit = padded_len(payload.len()).unwrap();
            pad(payload, &mut slot).unwrap();
            let mut object = vec![0u8; sealed_len(unit).unwrap()];
            seal(&mut Xor(key), &id, &nonce, &slot[..unit], &mut object).unwrap();
            let parts = parse(&object).unwrap();
            assert_eq!((parts.id, parts.nonce), (&id, &nonce));
            widths.push(parts.ciphertext.len());
            let mut out = vec![0u8; unit];
            open(&mut Xor(key), &object, &mut out).unwrap();
            opened.push(unpad(&out).unwrap().to_vec());
        }
        assert_eq!(opened, vec![tree_node.clone(), manifest.clone()]);
        assert_eq!(widths, vec![32, 64]);
    }
}
