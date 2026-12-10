//! 读屏焦点遍历核：语义树按文档序深度优先排出阅读序，单指前后滑移移动焦点，
//! 双击触发焦点节点的动作，播报给出角色、标签与状态。
//!
//! 节点是调用方一张扁平表里的条目，树形靠每个条目的两个序号链接——首孩子与
//! 下一个兄弟（首个孩子、下一个兄弟的存法：不占孩子的名单，深度也不设帽）。
//! 阅读序由调用方递缓冲来放，本模块不分配。

use crate::{ACTION_NONE, LABEL_MAX, NONE, ROLE_IMAGE};

/// 节点表与阅读序缓冲的毛病。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 阅读序缓冲比节点表短：每个节点要占一格。
    BufferTooSmall,
    /// 根号不在节点表里。
    BadRoot,
    /// 孩子号或兄弟号不在节点表里。
    BadLink,
    /// 不是一棵树：同一个节点被两处指着、根被别人指着或带着兄弟、有节点从根走不到。
    NotATree,
    /// 标签超过 [`LABEL_MAX`] 字节。
    BadLabel,
}

/// 语义树上的一个节点。字段可以手填；读屏开始前整张表验一遍（见 [`Reader::new`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    /// 角色，取值照 `berry-ui` 的 a11y 块（见 [`ROLE_BUTTON`](crate::ROLE_BUTTON)
    /// 等常量）。本核只认得出图片。
    pub role: u8,
    /// 状态位，原样进播报。本核不解释。
    pub state: u8,
    /// 动作号：0 是没有动作（[`ACTION_NONE`]），双击不触发；其余由调用方解释。
    pub action: u8,
    /// 标签的节数。
    pub label_len: u8,
    /// 标签，其余位置不用。
    pub label: [u8; LABEL_MAX],
    /// 首孩子在表里的序号；没有孩子是 [`NONE`]。
    pub child: u32,
    /// 下一个兄弟在表里的序号；没有是 [`NONE`]。根不许有兄弟。
    pub sibling: u32,
}

impl Node {
    /// 造一个叶子（没有孩子与兄弟）。标签超过 [`LABEL_MAX`] 字节报 [`Error::BadLabel`]。
    pub fn new(role: u8, label: &[u8], state: u8, action: u8) -> Result<Node, Error> {
        let mut node = Node {
            role,
            state,
            action,
            label_len: 0,
            label: [0; LABEL_MAX],
            child: NONE,
            sibling: NONE,
        };
        if label.len() > LABEL_MAX {
            return Err(Error::BadLabel);
        }
        node.label[..label.len()].copy_from_slice(label);
        node.label_len = label.len() as u8;
        Ok(node)
    }

    /// 标签的字节。手填的 `label_len` 可以越过 [`LABEL_MAX`]，这里最多给到帽。
    pub fn label(&self) -> &[u8] {
        &self.label[..(self.label_len as usize).min(LABEL_MAX)]
    }
}

/// 一条播报。文案的本地化归 `berry-i18n`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speech<'a> {
    /// 播角色、标签与状态。
    Node {
        /// 焦点节点的角色。
        role: u8,
        /// 焦点节点的标签（可以是空的——只有图片另走下一项）。
        label: &'a [u8],
        /// 焦点节点的状态位。
        state: u8,
    },
    /// 焦点落在无标签的图片上：不播空标签，交给端侧视觉模型补全图标的语义描述。
    /// `node` 是这张图在节点表里的序号。
    DescriptionNeeded {
        /// 无标签的图片在节点表里的序号。
        node: u32,
    },
}

fn speech(node: &Node, index: u32) -> Speech<'_> {
    let label = node.label();
    if node.role == ROLE_IMAGE && label.is_empty() {
        Speech::DescriptionNeeded { node: index }
    } else {
        Speech::Node { role: node.role, label, state: node.state }
    }
}

/// 读屏状态机：拿着排好的阅读序与焦点位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reader<'a> {
    nodes: &'a [Node],
    order: &'a [u32],
    at: usize,
}

impl<'a> Reader<'a> {
    /// 验整张表、排出阅读序，焦点落在阅读序的第一个节点上。
    ///
    /// 出错时报出是哪一种毛病，缓冲里剩什么不算数。空表（没有节点）读不出东西，
    /// 根号不看。
    pub fn new(nodes: &'a [Node], root: u32, order: &'a mut [u32]) -> Result<Reader<'a>, Error> {
        let n = nodes.len();
        if order.len() < n {
            return Err(Error::BufferTooSmall);
        }
        let order = &mut order[..n];

        // 缓冲先当计数器：先记每个节点被人指着几次。
        for (i, node) in nodes.iter().enumerate() {
            if node.label_len as usize > LABEL_MAX {
                return Err(Error::BadLabel);
            }
            order[i] = 0;
        }
        if n == 0 {
            return Ok(Reader { nodes, order, at: 0 });
        }
        let root = root as usize;
        if root >= n {
            return Err(Error::BadRoot);
        }
        if nodes[root].sibling != NONE {
            return Err(Error::NotATree);
        }
        for node in nodes.iter() {
            for link in [node.child, node.sibling] {
                if link == NONE {
                    continue;
                }
                let link = link as usize;
                if link >= n {
                    return Err(Error::BadLink);
                }
                order[link] += 1;
                if order[link] > 1 {
                    return Err(Error::NotATree);
                }
            }
        }
        if order[root] != 0 {
            return Err(Error::NotATree);
        }

        // 深度优先：先根后子，兄弟从左到右。栈与输出共用这一段缓冲——输出从 0
        // 往上写，待访问的节点从 n 往下压。到这儿每个节点至多被推进一次（至多
        // 一处指着它，根没有人指、也不带兄弟），所以两边碰不上。
        let (mut written, mut top) = (0, n - 1);
        order[top] = root as u32;
        while top < n {
            let x = order[top] as usize;
            order[written] = x as u32;
            written += 1;
            top += 1;
            let node = &nodes[x];
            // 兄弟先进、孩子后进：孩子先被访问。
            for link in [node.sibling, node.child] {
                if link != NONE {
                    top -= 1;
                    order[top] = link;
                }
            }
        }
        if written != n {
            // 有节点从根走不到（成环的也在其内）：表里不只有一棵树。
            return Err(Error::NotATree);
        }
        Ok(Reader { nodes, order, at: 0 })
    }

    /// 阅读序里有几个节点。
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// 一个节点也没有。
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// 焦点排在阅读序的第几个（从 1 数）；空树是 0。
    pub fn position(&self) -> usize {
        if self.order.is_empty() {
            0
        } else {
            self.at + 1
        }
    }

    /// 焦点节点的序号；空树是 `None`。
    pub fn focus(&self) -> Option<u32> {
        self.order.get(self.at).copied()
    }

    /// 焦点节点的播报；空树是 `None`。
    pub fn current(&self) -> Option<Speech<'a>> {
        let index = self.focus()?;
        Some(speech(&self.nodes[index as usize], index))
    }

    /// 手指往后滑一下：焦点移到阅读序的下一个节点，给出它的播报。
    /// 已经在末尾：焦点不动，回 `None`（不绕回开头）。
    pub fn next(&mut self) -> Option<Speech<'a>> {
        if self.at + 1 >= self.order.len() {
            return None;
        }
        self.at += 1;
        self.current()
    }

    /// 手指往前滑一下：焦点移到阅读序的上一个节点，给出它的播报。
    /// 已经在开头：焦点不动，回 `None`。
    pub fn previous(&mut self) -> Option<Speech<'a>> {
        if self.at == 0 {
            return None;
        }
        self.at -= 1;
        self.current()
    }

    /// 双击：触发焦点节点的动作，给出它的动作号。焦点节点没有动作
    /// （或树是空的）回 `None`。
    pub fn activate(&self) -> Option<u8> {
        let action = self.focus().map(|index| self.nodes[index as usize].action)?;
        (action != ACTION_NONE).then_some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ACTION_NONE, ROLE_BUTTON, ROLE_DOCUMENT, ROLE_GAME_REGION, ROLE_IMAGE, ROLE_LIST_ITEM, ROLE_NONE,
        ROLE_TEXT, ROLE_TOGGLE, STATE_CHECKED, STATE_DISABLED, STATE_FOCUSED, STATE_KNOWN, STATE_SELECTED,
        STATE_VISIBLE,
    };

    // 状态位照 berry-ui 的 a11y 块：已停用是位 2、已勾选是位 3、已选中是位 4。
    const DISABLED: u8 = 1 << 2;
    const CHECKED: u8 = 1 << 3;
    const SELECTED: u8 = 1 << 4;

    #[test]
    fn role_and_state_numbers_mirror_berry_ui() {
        // 取值与 `berry_guiproto::surface` 的 `A11Y_ROLE_*`、`A11Y_STATE_*` 同号：本 crate
        // 零依赖、引不到那份，就把数钉在这里。
        assert_eq!(
            [ROLE_NONE, ROLE_BUTTON, ROLE_TEXT, ROLE_IMAGE, ROLE_TOGGLE, ROLE_LIST_ITEM, ROLE_DOCUMENT, ROLE_GAME_REGION],
            [0, 1, 2, 3, 4, 5, 6, 7]
        );
        assert_eq!([STATE_VISIBLE, STATE_FOCUSED, STATE_DISABLED, STATE_CHECKED, STATE_SELECTED], [1, 2, 4, 8, 16]);
        assert_eq!(STATE_KNOWN, 0b1_1111);
        assert_eq!((ACTION_NONE, NONE), (0, u32::MAX));
        assert_eq!(LABEL_MAX, 64, "标签帽照 berry-ui a11y 块的上限");
    }

    #[test]
    fn a_label_is_capped_at_sixty_four_bytes() {
        let full = [b'x'; LABEL_MAX];
        let node = Node::new(ROLE_TEXT, &full, 0, 0).unwrap();
        assert_eq!(node.label(), &full[..]);
        assert_eq!((node.label_len, node.child, node.sibling), (64, NONE, NONE), "新造的是叶子");
        assert_eq!(Node::new(ROLE_TEXT, b"", 0, 0).unwrap().label(), b"");
        assert_eq!(Node::new(ROLE_TEXT, &[b'x'; LABEL_MAX + 1], 0, 0).err(), Some(Error::BadLabel));
        assert_eq!(Node::new(ROLE_TEXT, &[b'x'; 255], 0, 0).err(), Some(Error::BadLabel));
        // 手填的 label_len 越过帽：label() 最多给到帽，不越界。
        for len in [65u8, 200, 255] {
            let mut raw = Node::new(ROLE_TEXT, &full, 0, 0).unwrap();
            raw.label_len = len;
            assert_eq!(raw.label(), &full[..]);
        }
    }

    // 样本树。表里的序号故意不按文档序排——阅读序得从链接走出来：
    //
    //     0 设置
    //     ├─ 3 Wi-Fi（开关，已勾选、已停用）
    //     │     └─ 2 无标签的图片
    //     └─ 1 蓝牙（开关）
    //           └─ 4 设备名（文本，已选中）
    fn sample() -> Vec<Node> {
        let mut nodes = vec![
            Node::new(ROLE_NONE, "设置".as_bytes(), 0, 0).unwrap(),
            Node::new(ROLE_TOGGLE, "无线".as_bytes(), 0, 0).unwrap(),
            Node::new(ROLE_IMAGE, b"", 0, 0).unwrap(),
            Node::new(ROLE_TOGGLE, b"Wi-Fi", CHECKED | DISABLED, 7).unwrap(),
            Node::new(ROLE_TEXT, "设备名".as_bytes(), SELECTED, 3).unwrap(),
        ];
        nodes[0].child = 3;
        nodes[3].sibling = 1;
        nodes[3].child = 2;
        nodes[1].child = 4;
        nodes
    }

    // 上面那棵树按文档序深度优先走出来的阅读序。
    const SAMPLE_ORDER: [u32; 5] = [0, 3, 2, 1, 4];

    fn speech<'a>(role: u8, label: &'a [u8], state: u8) -> Option<Speech<'a>> {
        Some(Speech::Node { role, label, state })
    }

    #[test]
    fn the_reading_order_is_the_tree_walked_in_document_order() {
        let nodes = sample();
        let mut order = [u32::MAX; 8]; // 比节点表长：只用前 5 格
        let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!((reader.len(), reader.is_empty()), (5, false));

        // 开局焦点在第一个节点；一步后滑一个，次序照手走的那条。
        assert_eq!((reader.position(), reader.focus()), (1, Some(0)));
        assert_eq!(reader.current(), speech(ROLE_NONE, "设置".as_bytes(), 0));
        assert_eq!(reader.next(), speech(ROLE_TOGGLE, b"Wi-Fi", CHECKED | DISABLED));
        assert_eq!((reader.position(), reader.focus()), (2, Some(3)));
        assert_eq!(reader.next(), Some(Speech::DescriptionNeeded { node: 2 }));
        assert_eq!((reader.position(), reader.focus()), (3, Some(2)));
        assert_eq!(reader.next(), speech(ROLE_TOGGLE, "无线".as_bytes(), 0));
        assert_eq!(reader.next(), speech(ROLE_TEXT, "设备名".as_bytes(), SELECTED));
        assert_eq!((reader.position(), reader.focus()), (5, Some(4)));
        assert_eq!(reader.next(), None, "末尾再后滑：到头");
        assert_eq!(reader.current(), speech(ROLE_TEXT, "设备名".as_bytes(), SELECTED), "到头时焦点不动");

        // 前滑原路退回。
        assert_eq!(reader.previous(), speech(ROLE_TOGGLE, "无线".as_bytes(), 0));
        assert_eq!(reader.previous(), Some(Speech::DescriptionNeeded { node: 2 }));
        assert_eq!(reader.previous(), speech(ROLE_TOGGLE, b"Wi-Fi", CHECKED | DISABLED));
        assert_eq!(reader.previous(), speech(ROLE_NONE, "设置".as_bytes(), 0));
        assert_eq!((reader.position(), reader.focus()), (1, Some(0)));
        assert_eq!(reader.previous(), None, "开头再前滑：到头");
        assert_eq!(reader.current(), speech(ROLE_NONE, "设置".as_bytes(), 0), "到头时焦点不动");
        // 读屏不再用之后，缓冲里留下的就是阅读序；多出来的格子没被碰。
        assert_eq!(&order[..5], &SAMPLE_ORDER[..]);
        assert_eq!(&order[5..], &[u32::MAX; 3]);
    }

    #[test]
    fn the_reading_order_follows_the_links_not_the_table_order() {
        // 同一棵树换一种编号：根排在表尾，孩子倒着排。阅读序不变的是「谁先谁后」。
        //     4 根 → 3 → 1；3 → 2；根的另一个孩子 0
        let mut nodes = vec![
            Node::new(ROLE_TEXT, b"second", 0, 0).unwrap(), // 0
            Node::new(ROLE_TEXT, b"leaf", 0, 0).unwrap(),   // 1
            Node::new(ROLE_TEXT, b"child", 0, 0).unwrap(),  // 2
            Node::new(ROLE_TEXT, b"first", 0, 0).unwrap(),  // 3
            Node::new(ROLE_TEXT, b"root", 0, 0).unwrap(),   // 4
        ];
        nodes[4].child = 3;
        nodes[3].sibling = 0;
        nodes[3].child = 2;
        nodes[2].sibling = 1;
        let mut order = [0u32; 5];
        let mut reader = Reader::new(&nodes, 4, &mut order).unwrap();
        assert_eq!(reader.focus(), Some(4), "根号是 4：开局焦点在根上");
        let label_of = |speech: Option<Speech<'_>>| match speech {
            Some(Speech::Node { label, .. }) => label.to_vec(),
            other => panic!("不是节点播报：{other:?}"),
        };
        let mut names = vec![label_of(reader.current())];
        while let Some(next) = reader.next() {
            names.push(label_of(Some(next)));
        }
        assert_eq!(names, [b"root".to_vec(), b"first".to_vec(), b"child".to_vec(), b"leaf".to_vec(), b"second".to_vec()]);
        assert_eq!(order, [4, 3, 2, 1, 0]);
    }

    #[test]
    fn swiping_past_either_end_leaves_the_focus_where_it_is() {
        let nodes = sample();
        let mut order = [0u32; 5];
        let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
        // 在开头连前滑三次：只报一次到头，焦点不动。
        assert_eq!((reader.previous(), reader.previous(), reader.previous()), (None, None, None));
        assert_eq!((reader.position(), reader.focus()), (1, Some(0)));
        // 从第 1 个后滑四步走到第 5 个，第五步就到头；再滑还是到头。
        for position in 2..=5 {
            assert!(reader.next().is_some());
            assert_eq!(reader.position(), position);
        }
        assert_eq!((reader.next(), reader.next(), reader.next()), (None, None, None));
        assert_eq!((reader.position(), reader.focus()), (5, Some(4)));
        // 到头之后前滑还走得动。
        assert_eq!(reader.previous().is_some(), true);
        assert_eq!(reader.position(), 4);
    }

    #[test]
    fn a_single_node_tree_starts_and_ends_on_it() {
        let nodes = [Node::new(ROLE_BUTTON, b"OK", 0, 1).unwrap()];
        let mut order = [0u32; 1];
        let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!((reader.len(), reader.position(), reader.focus()), (1, 1, Some(0)));
        assert_eq!((reader.next(), reader.previous()), (None, None));
        assert_eq!(reader.activate(), Some(1));
    }

    #[test]
    fn a_double_tap_triggers_the_focused_node_s_action() {
        let nodes = sample();
        let mut order = [0u32; 5];
        let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
        // 双击打到的是焦点那一个：Wi-Fi 的动作号是 7，它底下的图片与旁边的蓝牙没有动作。
        assert_eq!(reader.activate(), None, "根的动作号是 0");
        reader.next();
        assert_eq!((reader.focus(), reader.activate()), (Some(3), Some(7)));
        reader.next();
        assert_eq!((reader.focus(), reader.activate()), (Some(2), None));
        reader.previous();
        assert_eq!(reader.activate(), Some(7), "前滑回去还是它");
        // 动作号原样给出，不认得的号也照给。
        let odd = [Node::new(ROLE_BUTTON, b"x", 0, 200).unwrap()];
        let mut order = [0u32; 1];
        let reader = Reader::new(&odd, 0, &mut order).unwrap();
        assert_eq!(reader.activate(), Some(200));
    }

    #[test]
    fn state_bits_go_into_the_announcement() {
        for state in [0u8, 1, CHECKED, DISABLED | SELECTED, 0x80, 0xFF] {
            let nodes = [Node::new(ROLE_TOGGLE, b"t", state, 0).unwrap()];
            let mut order = [0u32; 1];
            let reader = Reader::new(&nodes, 0, &mut order).unwrap();
            assert_eq!(reader.current(), Some(Speech::Node { role: ROLE_TOGGLE, label: b"t", state }));
        }
    }

    #[test]
    fn an_unlabeled_image_goes_to_the_description_hook() {
        let image = |label: &[u8]| Node::new(ROLE_IMAGE, label, SELECTED, 9).unwrap();
        // 无标签的图片：不播空标签，报出是哪一个节点；动作号还在，双击照常触发。
        let nodes = [image(b"")];
        let mut order = [0u32; 1];
        let reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!((reader.current(), reader.activate()), (Some(Speech::DescriptionNeeded { node: 0 }), Some(9)));
        // 有标签的图片照常播。
        let nodes = [image(b"logo")];
        let mut order = [0u32; 1];
        let reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!(reader.current(), speech(ROLE_IMAGE, b"logo", SELECTED));
        // 空标签的别的角色照常播空标签——只有图片走补全。
        let nodes = [Node::new(ROLE_BUTTON, b"", 0, 0).unwrap()];
        let mut order = [0u32; 1];
        let reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!(reader.current(), speech(ROLE_BUTTON, b"", 0));
        // 挂点报的是表里的序号。
        let mut nodes = vec![Node::new(ROLE_NONE, b"root", 0, 0).unwrap(), image(b"")];
        nodes[0].child = 1;
        let mut order = [0u32; 2];
        let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
        assert_eq!(reader.next(), Some(Speech::DescriptionNeeded { node: 1 }));
    }

    #[test]
    fn an_empty_tree_reads_nothing() {
        for root in [0, 5, NONE] {
            let mut order = [];
            let mut reader = Reader::new(&[], root, &mut order).unwrap();
            assert_eq!((reader.len(), reader.is_empty(), reader.position(), reader.focus()), (0, true, 0, None));
            assert_eq!(reader.current(), None);
            assert_eq!((reader.next(), reader.previous()), (None, None));
            assert_eq!(reader.activate(), None);
        }
        // 缓冲再长也是空的。
        let mut order = [7u32; 3];
        let reader = Reader::new(&[], 0, &mut order).unwrap();
        assert_eq!((reader.len(), reader.current()), (0, None));
        assert_eq!(order, [7, 7, 7], "空表不碰缓冲");
    }

    // n 个带名字的叶子，标签是序号的英文。
    fn leaves(n: usize) -> Vec<Node> {
        const NAMES: [&[u8]; 8] = [b"zero", b"one", b"two", b"three", b"four", b"five", b"six", b"seven"];
        (0..n).map(|i| Node::new(ROLE_BUTTON, NAMES[i], 0, i as u8).unwrap()).collect()
    }

    #[test]
    fn a_malformed_table_is_refused_and_says_why() {
        let refused = |nodes: &[Node], root: u32| Reader::new(nodes, root, &mut [0u32; 8]).err();
        assert_eq!(refused(&leaves(1), 0), None, "一个节点就是一棵树");
        assert_eq!(refused(&leaves(5), 0), Some(Error::NotATree), "五个互不相连的叶子：四个没人指");

        // 缓冲比表短。
        assert_eq!(Reader::new(&leaves(5), 0, &mut [0u32; 4]).err(), Some(Error::BufferTooSmall));
        assert_eq!(Reader::new(&leaves(5), 0, &mut []).err(), Some(Error::BufferTooSmall));

        // 根号不在表里。
        assert_eq!(refused(&leaves(5), 5), Some(Error::BadRoot));
        assert_eq!(refused(&leaves(5), NONE), Some(Error::BadRoot));
        assert_eq!(refused(&leaves(5), u32::MAX - 1), Some(Error::BadRoot));

        // 链接不在表里。
        let mut t = leaves(3);
        t[0].child = 3;
        assert_eq!(refused(&t, 0), Some(Error::BadLink), "子号恰是表的长度");
        t[0].child = u32::MAX - 1;
        assert_eq!(refused(&t, 0), Some(Error::BadLink), "NONE 之外的最大号");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].sibling = 99;
        assert_eq!(refused(&t, 0), Some(Error::BadLink), "兄弟号越界");
        t[1].sibling = 1 << 20;
        assert_eq!(refused(&t, 0), Some(Error::BadLink));

        // 不是一棵树。
        let mut t = leaves(3);
        t[0].sibling = 1;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "根带着兄弟");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].sibling = 0;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "根被自己的子节点指回去");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].child = 2;
        t[1].sibling = 2;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "一个节点的子节点与兄弟是同一个节点");
        let mut t = leaves(4);
        t[0].child = 1;
        t[1].sibling = 2;
        t[1].child = 3;
        t[2].child = 3;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "一个节点两个父节点");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].child = 1;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "子节点指回自己");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].child = 2;
        t[2].sibling = 1;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "环：1 → 2 → 1");
        let mut t = leaves(3);
        t[0].child = 1;
        t[1].sibling = 0;
        t[1].child = 2;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "环里有根");
        let mut t = leaves(5);
        t[0].child = 1;
        t[3].child = 4;
        t[4].sibling = 3;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "从根走不到的环");
        let mut t = leaves(5);
        t[0].child = 1;
        t[1].sibling = 2;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "两个节点没人指");
        let mut t = leaves(5);
        t[4].child = 0;
        t[0].sibling = 1;
        t[1].sibling = 2;
        t[2].sibling = 3;
        assert_eq!(refused(&t, 4), None, "五个连成一串：一棵树");
        t[3].sibling = 4;
        assert_eq!(refused(&t, 4), Some(Error::NotATree), "末一个指回根");

        // 标签过长。第三个节点从根走不到——标签是整张表验一遍，先于树形。
        let mut t = leaves(4);
        t[0].child = 1;
        t[1].sibling = 2;
        t[3].label_len = LABEL_MAX as u8 + 1;
        assert_eq!(refused(&t, 0), Some(Error::BadLabel));
        t[3].label_len = 255;
        assert_eq!(refused(&t, 0), Some(Error::BadLabel));
        t[3].label_len = LABEL_MAX as u8;
        assert_eq!(refused(&t, 0), Some(Error::NotATree), "恰是帽的长度合法：剩下的问题是没有节点指着它");
    }

    // 参照：另写一遍——递归走，走到的记下来，第二次走到就判错。不看实现，只看
    // 「从根出发、每个节点恰好走到一次、根没有兄弟、链接都在表里」。
    fn reference(nodes: &[Node], root: u32) -> Option<Vec<u32>> {
        fn walk(nodes: &[Node], index: u32, seen: &mut Vec<u32>) -> Option<()> {
            if index == NONE {
                return Some(());
            }
            let node = nodes.get(index as usize)?;
            if seen.contains(&index) {
                return None;
            }
            seen.push(index);
            walk(nodes, node.child, seen)?;
            walk(nodes, node.sibling, seen)
        }
        if nodes.is_empty() {
            return Some(Vec::new());
        }
        if nodes.iter().any(|node| node.label_len as usize > LABEL_MAX) {
            return None;
        }
        let mut seen = Vec::new();
        walk(nodes, root, &mut seen)?;
        if root != NONE && nodes[root as usize].sibling != NONE {
            return None;
        }
        (seen.len() == nodes.len()).then_some(seen)
    }

    #[test]
    fn every_link_assignment_on_four_nodes_agrees_with_the_reference() {
        // 四个节点、八个链接格，每格取 0、1、2、3 或 NONE：全部 5 的 8 次方种，各配四个根。
        const N: usize = 4;
        const VALUES: [u32; N + 1] = [0, 1, 2, 3, NONE];
        let base = leaves(N);
        let mut cases = 0u64;
        let mut accepted = 0u64;
        for code in 0..(VALUES.len() as u64).pow(N as u32 * 2) {
            let mut nodes = base.clone();
            let mut rest = code;
            for node in &mut nodes {
                node.child = VALUES[(rest % 5) as usize];
                rest /= 5;
                node.sibling = VALUES[(rest % 5) as usize];
                rest /= 5;
            }
            for root in [0, 1, 2, 3] {
                let mut order = [0u32; N];
                let got = Reader::new(&nodes, root, &mut order);
                match (got, reference(&nodes, root)) {
                    (Ok(reader), Some(want)) => {
                        accepted += 1;
                        assert_eq!(reader.order, &want[..], "links {code} root {root}");
                        assert_eq!(order, &want[..], "缓冲里留的是阅读序");
                    }
                    (Err(_), None) => {}
                    (got, want) => panic!("links {code} root {root}: 读面 {got:?}，参照 {want:?}"),
                }
                cases += 1;
            }
        }
        // 收下的数照形状手数：四个节点、根固定，链 6 棵、三个叶子 6 棵、根带两个孩子（其中一个
        // 再带一个，谁先谁后两种）12 棵、根的孩子带两个孩子 6 棵——每个根 30 棵。
        assert_eq!((cases, accepted), (390_625 * 4, 30 * 4));
    }
}
