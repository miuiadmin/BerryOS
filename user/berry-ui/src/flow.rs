//! berry-ui 逐行装页（2026-12-05 显示适配与设计令牌底座第 4 步）。
//!
//! 页面里的行随字号比例与显示密度变高：用户把字号调到 200%，设置主页在大档多出约三百像素，紧凑档
//! 整页都放不下。没有滚动容器的页面按**量出来的行高**分页：每加一行就布局一次、量它的高，这一页放
//! 不下就另起一页。行高不手抄——行里是什么组件、字多大都不必知道，比例再变也照量。
//!
//! 用法：建页时在每页都在的件（标题、分隔线）之后开一个 [`Pager`]，告诉它要建第几页、行区有多高、
//! 翻页行有多高；每建完一行调一次 [`Pager::place`]。它返回这一行留没留在要建的那一页，没留的它已经从树上摘掉
//! （行还是要建——不建量不出高）。全部行装完后 [`Pager::next_first`] 说这一页之后还有没有行、
//! [`Pager::last_page`] 说末页是第几页，应用据此出翻页钮。
//!
//! 约定：行是同一个容器的直接子节点，按显示顺序逐行装页，行间缝是同一个值。每页开头的那一行再高
//! 也留（留白比丢行好），它的底边越界由页底裁掉。零分配、零 panic。

use crate::desc::NodeId;
use crate::{Ui, UiError};

/// 逐行装页的游标：记着装到第几页、当前页用到多高、下一页从第几行起。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pager {
    /// 要建第几页（从 0 起）。
    target: usize,
    /// 当前行落在第几页——随装页推进，装完最后一行时就是末页的页号。
    page: usize,
    /// 当前页已用到的高度（行区顶起算，含行下面的缝）。
    y: u32,
    /// 行区可用高（从行区顶起算）。
    avail: u32,
    /// 翻页行的高（量出来的——不是末页的页都要给它留出位置）。
    pager_h: u32,
    /// 已归页的行数（下一行的序号）。
    row: usize,
    /// 要建的那一页的下一页从第几行起。
    next_first: Option<usize>,
}

impl Pager {
    /// 开一个游标：`target` 是要建的页号（从 0 起），`avail` 是行区可用高（像素，从行区顶起算——两个
    /// 端点要取同一个原点），`pager_h` 是翻页行的高（像素，量出来的：翻页行里是什么、字多大都不必知道，
    /// 建一行样件布局一次取它的高）。不是末页的页，最后一行之下要给翻页行留出「一行缝加 `pager_h`」。
    pub const fn new(target: usize, avail: u32, pager_h: u32) -> Pager {
        Pager { target, page: 0, y: 0, avail, pager_h, row: 0, next_first: None }
    }

    /// 把刚加进行区的一行 `unit` 归页。`gap` 是行间缝，`last` 说这是不是最后一行。返回真 = 这一行留在
    /// 要建的那一页；假 = 它属于别的页，已经从树上摘掉。
    ///
    /// 行高是量出来的：先布局一次再取 `unit` 的高。
    pub fn place<const N: usize>(&mut self, ui: &mut Ui<N>, unit: NodeId, gap: u32, last: bool) -> Result<bool, UiError> {
        let pager_h = self.pager_h;
        ui.layout();
        let h = ui.bounds(unit)?.h.max(0) as u32;
        let bottom = self.y.saturating_add(h);
        let fits = bottom <= self.avail && (last || bottom.saturating_add(gap).saturating_add(pager_h) <= self.avail);
        if self.y > 0 && !fits {
            // 这一行在当前页放不下：另起一页。页首那一行不再判放不放得下。
            self.page += 1;
            self.y = 0;
        }
        let kept = self.page == self.target;
        if !kept {
            ui.remove(unit)?;
            if self.page > self.target && self.next_first.is_none() {
                self.next_first = Some(self.row);
            }
        }
        self.y = self.y.saturating_add(h).saturating_add(gap);
        self.row += 1;
        Ok(kept)
    }

    /// 要建的那一页的下一页从第几行起：`None` = 它是末页。
    pub fn next_first(&self) -> Option<usize> {
        self.next_first
    }

    /// 末页的页号（从 0 起）：已归页的行里最末一行所在的那一页。要建的页号比它大，说明比例变了之后
    /// 这一页已经不存在——调用方按它重建。
    pub fn last_page(&self) -> usize {
        self.page
    }

    /// 行区可用高（构造时给的那一个）。
    pub fn avail(&self) -> u32 {
        self.avail
    }

    /// 翻页行的高（构造时给的那一个）。
    pub fn pager_h(&self) -> u32 {
        self.pager_h
    }
}
