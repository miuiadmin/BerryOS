//! 逻辑方向：逻辑边按书写方向解析成物理左右，坐标按父容器宽水平镜像。全是整数；镜像是按 32 位回绕算的，
//! 极值上不 panic，镜像两次仍然回到原处。

/// 书写方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 左到右。
    Ltr,
    /// 右到左。
    Rtl,
}

impl Direction {
    /// 由嵌入级来：偶数左到右，奇数右到左（UAX #9 的 BD3）。
    pub const fn of_level(level: u8) -> Direction {
        if level & 1 == 0 {
            Direction::Ltr
        } else {
            Direction::Rtl
        }
    }

    /// 另一个方向。
    pub const fn flip(self) -> Direction {
        match self {
            Direction::Ltr => Direction::Rtl,
            Direction::Rtl => Direction::Ltr,
        }
    }
}

/// 逻辑边：`Start` 是一段文字起头的那一端，`End` 是收尾的那一端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineEdge {
    /// 行首那一边。
    Start,
    /// 行尾那一边。
    End,
}

impl InlineEdge {
    /// 另一边。
    pub const fn flip(self) -> InlineEdge {
        match self {
            InlineEdge::Start => InlineEdge::End,
            InlineEdge::End => InlineEdge::Start,
        }
    }

    /// 按书写方向解析成物理边：左到右时行首在左，右到左时行首在右。
    pub const fn physical(self, dir: Direction) -> PhysicalEdge {
        match (self, dir) {
            (InlineEdge::Start, Direction::Ltr) | (InlineEdge::End, Direction::Rtl) => PhysicalEdge::Left,
            _ => PhysicalEdge::Right,
        }
    }
}

/// 物理边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalEdge {
    /// 左。
    Left,
    /// 右。
    Right,
}

/// 水平镜像一个横坐标：`x` 是矩形从容器的物理左边量起的横坐标，`w` 是矩形的宽，`container` 是容器的宽。
/// 算的是 `container - x - w`；三个量都落在容器的正常范围里时结果就是它，出了范围按 32 位回绕，不 panic。
pub const fn mirror_x(x: i32, w: i32, container: i32) -> i32 {
    container.wrapping_sub(x).wrapping_sub(w)
}

/// 逻辑内联坐标转物理横坐标：`inline` 是矩形从行首量起的偏移，`w` 是矩形的宽，`container` 是容器的宽。
pub const fn inline_to_x(inline: i32, w: i32, container: i32, dir: Direction) -> i32 {
    match dir {
        Direction::Ltr => inline,
        Direction::Rtl => mirror_x(inline, w, container),
    }
}

/// 物理横坐标转逻辑内联坐标，是 [`inline_to_x`] 的逆。
pub const fn x_to_inline(x: i32, w: i32, container: i32, dir: Direction) -> i32 {
    inline_to_x(x, w, container, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_resolve_by_direction() {
        assert_eq!(InlineEdge::Start.physical(Direction::Ltr), PhysicalEdge::Left);
        assert_eq!(InlineEdge::End.physical(Direction::Ltr), PhysicalEdge::Right);
        assert_eq!(InlineEdge::Start.physical(Direction::Rtl), PhysicalEdge::Right);
        assert_eq!(InlineEdge::End.physical(Direction::Rtl), PhysicalEdge::Left);
        // 换一头与换个方向，效果一样；换一头必然落到另一边。
        for edge in [InlineEdge::Start, InlineEdge::End] {
            assert_eq!(edge.flip().flip(), edge);
            for dir in [Direction::Ltr, Direction::Rtl] {
                assert_eq!(edge.flip().physical(dir), edge.physical(dir.flip()));
                assert_ne!(edge.flip().physical(dir), edge.physical(dir));
            }
        }
    }

    #[test]
    fn level_parity_is_direction() {
        for level in 0..=126u8 {
            assert_eq!(Direction::of_level(level), if level & 1 == 0 { Direction::Ltr } else { Direction::Rtl });
        }
    }

    #[test]
    fn mirroring_round_trips() {
        for container in [0, 1, 7, 100, 1080] {
            for w in 0..=container {
                for x in 0..=container - w {
                    assert_eq!(mirror_x(mirror_x(x, w, container), w, container), x);
                    assert_eq!(inline_to_x(x, w, container, Direction::Ltr), x);
                    assert_eq!(inline_to_x(x, w, container, Direction::Rtl), mirror_x(x, w, container));
                    for dir in [Direction::Ltr, Direction::Rtl] {
                        assert_eq!(x_to_inline(inline_to_x(x, w, container, dir), w, container, dir), x);
                    }
                }
            }
        }
    }

    #[test]
    fn extremes_wrap_instead_of_panicking() {
        for (x, w, container) in [(i32::MIN, 0, i32::MAX), (i32::MAX, i32::MAX, i32::MIN), (i32::MIN, i32::MIN, i32::MIN), (-1, 1, 0)] {
            let mirrored = mirror_x(x, w, container);
            assert_eq!(mirror_x(mirrored, w, container), x, "回绕算术下镜像两次仍回到原处");
            assert_eq!(inline_to_x(x, w, container, Direction::Rtl), mirrored);
            assert_eq!(x_to_inline(mirrored, w, container, Direction::Rtl), x);
            assert_eq!(inline_to_x(x, w, container, Direction::Ltr), x);
        }
    }

    #[test]
    fn concrete_mirroring() {
        // 容器宽 100：宽 10 的返回箭头在左到右时贴左（x 是 4），右到左时贴右（x 是 86）。
        assert_eq!(inline_to_x(4, 10, 100, Direction::Ltr), 4);
        assert_eq!(inline_to_x(4, 10, 100, Direction::Rtl), 86);
        // 宽 60 的滑轨居中（x 是 20），轨钮宽 6 在轨上从轨首偏移 0：左到右落在 x 是 20，右到左落在 x 是 74。
        assert_eq!(inline_to_x(20, 60, 100, Direction::Rtl), 20);
        assert_eq!(inline_to_x(20 + 0, 6, 100, Direction::Ltr), 20);
        assert_eq!(inline_to_x(20 + 0, 6, 100, Direction::Rtl), 74);
    }
}
