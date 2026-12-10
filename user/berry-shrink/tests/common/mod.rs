#![allow(dead_code)]

/// 测试共用的定种子伪随机数发生器：xorshift64*，低位花纹少。
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// 取 `0` 到 `n - 1` 之间的一个数（取高位）。
    pub fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 33) % n
    }
}
