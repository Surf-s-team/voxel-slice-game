//! 玩家背包纯逻辑层：快捷栏 9 格 + 背包 27 格，单格堆叠上限 999。
//! 不依赖渲染/窗口，便于单元测试与存档对接。

pub use core_gen::inventory::{
    starting_inventory, InventorySave, ItemStack, BACKPACK_SLOTS, HOTBAR_SLOTS, STACK_LIMIT,
};
use core_world::BlockId;

/// 槽位区域：快捷栏或背包。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotArea {
    Hotbar,
    Backpack,
}

/// 玩家完整背包。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub hotbar: [ItemStack; HOTBAR_SLOTS],
    pub backpack: [ItemStack; BACKPACK_SLOTS],
    pub selected: usize,
    /// 背包面板是否打开（由 Action::Inventory 切换）。
    pub open: bool,
    /// 面板内当前拾起/待放置的鼠标持物（None 表示空手）。
    pub cursor: Option<ItemStack>,
}

impl Default for Inventory {
    fn default() -> Self {
        Self::starting()
    }
}

impl Inventory {
    /// 初始背包：5 格基础方块各 64。
    pub fn starting() -> Self {
        let save = starting_inventory();
        Self {
            hotbar: save.hotbar,
            backpack: save.backpack,
            selected: 0,
            open: false,
            cursor: None,
        }
    }

    pub fn from_save(save: InventorySave, selected: usize) -> Self {
        Self {
            hotbar: save.hotbar,
            backpack: save.backpack,
            selected: selected.min(HOTBAR_SLOTS - 1),
            open: false,
            cursor: None,
        }
    }

    pub fn to_save(&self) -> InventorySave {
        InventorySave {
            hotbar: self.hotbar,
            backpack: self.backpack,
        }
    }

    /// 当前选中快捷栏格。
    pub fn selected_stack(&self) -> Option<ItemStack> {
        let s = self.hotbar[self.selected.min(HOTBAR_SLOTS - 1)];
        if s.is_empty() { None } else { Some(s) }
    }

    pub fn selected_block(&self) -> BlockId {
        self.selected_stack().map(|s| s.block).unwrap_or(BlockId::Air)
    }

    /// 下一次 `place_screen_cell` 实际会使用的方块：与「先 `refill_selected_from_backpack` 再取
    /// `selected_block()`」同源——选中格为空时取背包第一格非空物品；两处都空则为 `Air`。
    /// 供 `screen_selection_state` 的右半格（可放置）预览使用，不修改背包。
    pub fn preview_selected_block(&self) -> BlockId {
        if let Some(s) = self.selected_stack() {
            return s.block;
        }
        self.backpack
            .iter()
            .find(|s| !s.is_empty())
            .map(|s| s.block)
            .unwrap_or(BlockId::Air)
    }

    pub fn select(&mut self, idx: usize) {
        self.selected = idx % HOTBAR_SLOTS;
    }

    pub fn select_prev(&mut self) {
        self.selected = (self.selected + HOTBAR_SLOTS - 1) % HOTBAR_SLOTS;
    }

    pub fn select_next(&mut self) {
        self.selected = (self.selected + 1) % HOTBAR_SLOTS;
    }

    pub fn slot(&self, area: SlotArea, idx: usize) -> Option<ItemStack> {
        match area {
            SlotArea::Hotbar => self.hotbar.get(idx).copied(),
            SlotArea::Backpack => self.backpack.get(idx).copied(),
        }
    }

    fn slot_mut(&mut self, area: SlotArea, idx: usize) -> Option<&mut ItemStack> {
        match area {
            SlotArea::Hotbar => self.hotbar.get_mut(idx),
            SlotArea::Backpack => self.backpack.get_mut(idx),
        }
    }

    /// 切换背包面板；关闭时把未放下的持物尽量退回背包（满则保留，避免吞物品）。
    pub fn toggle_open(&mut self) -> bool {
        self.open = !self.open;
        if !self.open {
            if let Some(held) = self.cursor.take() {
                let left = self.add_item(held.block, held.count);
                if left > 0 {
                    self.cursor = Some(ItemStack::new(held.block, left));
                    self.open = true;
                }
            }
        }
        self.open
    }

    /// 加入物品：先合并同物品未满堆，再占空格；hotbar 优先，背包兜底。
    /// 返回未能放入的剩余数量（0 表示全部放入）。
    pub fn add_item(&mut self, block: BlockId, count: u16) -> u16 {
        if block == BlockId::Air || count == 0 {
            return 0;
        }
        let mut left = count;
        for s in self.hotbar.iter_mut().chain(self.backpack.iter_mut()) {
            if !s.is_empty() && s.block == block && s.count < STACK_LIMIT && left > 0 {
                let take = left.min(STACK_LIMIT - s.count);
                s.count += take;
                left -= take;
            }
        }
        for s in self.hotbar.iter_mut().chain(self.backpack.iter_mut()) {
            if s.is_empty() && left > 0 {
                let take = left.min(STACK_LIMIT);
                *s = ItemStack::new(block, take);
                left -= take;
            }
        }
        left
    }

    /// 挖掘产物：沿用单格堆叠上限（999），优先进 hotbar，满了进 backpack；返回未装下的数量。
    pub fn add_mined(&mut self, block: BlockId, count: u16) -> u16 {
        self.add_item(block, count)
    }

    /// 当前背包格内物品的总数量（不含光标持物）。
    pub fn stored_count(&self) -> u16 {
        self.hotbar
            .iter()
            .chain(self.backpack.iter())
            .filter_map(|s| if s.is_empty() { None } else { Some(s.count as u32) })
            .fold(0u32, |a, b| a + b)
            .min(u16::MAX as u32) as u16
    }

    /// 指定方块当前已存储的数量。
    pub fn count_of(&self, block: BlockId) -> u16 {
        self.hotbar
            .iter()
            .chain(self.backpack.iter())
            .filter(|s| s.block == block && !s.is_empty())
            .map(|s| s.count as u32)
            .fold(0u32, |a, b| a + b)
            .min(u16::MAX as u32) as u16
    }

    /// 从指定格移除最多 `count` 个物品，返回实际移除数量。
    pub fn remove_from(&mut self, area: SlotArea, idx: usize, count: u16) -> u16 {
        let Some(s) = self.slot_mut(area, idx) else { return 0 };
        if s.is_empty() || count == 0 {
            return 0;
        }
        let take = s.count.min(count);
        s.count -= take;
        if s.count == 0 {
            *s = ItemStack::default();
        }
        take
    }

    /// 从当前选中快捷栏格消耗 `count` 个指定方块，返回是否足够并扣除。
    pub fn consume_selected(&mut self, block: BlockId, count: u16) -> bool {
        let s = &mut self.hotbar[self.selected.min(HOTBAR_SLOTS - 1)];
        if s.block != block || s.count < count || count == 0 {
            return false;
        }
        s.count -= count;
        if s.count == 0 {
            *s = ItemStack::default();
        }
        true
    }

    /// 若选中快捷栏格为空，从背包第一格非空物品补位到选中格。
    pub fn refill_selected_from_backpack(&mut self) -> bool {
        if !self.hotbar[self.selected].is_empty() {
            return false;
        }
        let Some(idx) = (0..BACKPACK_SLOTS)
            .find(|&i| !self.backpack[i].is_empty())
        else {
            return false;
        };
        let stack = self.backpack[idx];
        self.hotbar[self.selected] = stack;
        self.backpack[idx] = ItemStack::default();
        true
    }

    /// 交换两个槽位（同物品且合并后不超上限时，把 a 合并进 b 并清空 a）。
    pub fn swap_slot(&mut self, a: SlotArea, a_idx: usize, b: SlotArea, b_idx: usize) -> bool {
        let (Some(sa), Some(sb)) = (self.slot(a, a_idx), self.slot(b, b_idx)) else {
            return false;
        };
        if a == b && a_idx == b_idx {
            return true;
        }
        if sa.block == sb.block && sa.block != BlockId::Air {
            let total = sa.count as u32 + sb.count as u32;
            if total <= STACK_LIMIT as u32 {
                // 同类物品合并进目标格，源格清空
                *self.slot_mut(a, a_idx).unwrap() = ItemStack::default();
                *self.slot_mut(b, b_idx).unwrap() = ItemStack::new(sa.block, total as u16);
                return true;
            }
        }
        *self.slot_mut(a, a_idx).unwrap() = sb;
        *self.slot_mut(b, b_idx).unwrap() = sa;
        true
    }

    /// 在快捷栏与背包之间移动物品；同物品优先合并，空格直接搬运。
    pub fn move_between(&mut self, from: SlotArea, from_idx: usize, to: SlotArea, to_idx: usize) -> bool {
        let Some(src) = self.slot(from, from_idx) else { return false };
        let Some(dst) = self.slot(to, to_idx) else { return false };
        if src.is_empty() || (from == to && from_idx == to_idx) {
            return false;
        }
        if dst.is_empty() {
            return self.swap_slot(from, from_idx, to, to_idx);
        }
        if src.block == dst.block && dst.count < STACK_LIMIT {
            let move_n = src.count.min(STACK_LIMIT - dst.count);
            *self.slot_mut(to, to_idx).unwrap() = ItemStack::new(dst.block, dst.count + move_n);
            let rest = src.count - move_n;
            *self.slot_mut(from, from_idx).unwrap() = ItemStack::new(src.block, rest);
            return true;
        }
        self.swap_slot(from, from_idx, to, to_idx)
    }

    /// 背包格点击：空手拿起整格；持物时与点击格合并或交换（左键）。
    pub fn click_slot(&mut self, area: SlotArea, idx: usize) -> bool {
        let Some(clicked) = self.slot(area, idx) else { return false };
        let Some(held) = self.cursor else {
            if clicked.is_empty() {
                return false;
            }
            self.cursor = Some(clicked);
            *self.slot_mut(area, idx).unwrap() = ItemStack::default();
            return true;
        };
        if clicked.is_empty() {
            *self.slot_mut(area, idx).unwrap() = held;
            self.cursor = None;
            return true;
        }
        if clicked.block == held.block && clicked.count < STACK_LIMIT {
            let move_n = held.count.min(STACK_LIMIT - clicked.count);
            *self.slot_mut(area, idx).unwrap() = ItemStack::new(clicked.block, clicked.count + move_n);
            let rest = held.count - move_n;
            self.cursor = if rest == 0 { None } else { Some(ItemStack::new(held.block, rest)) };
            return true;
        }
        *self.slot_mut(area, idx).unwrap() = held;
        self.cursor = Some(clicked);
        true
    }

    /// 右键点击背包格：空手拆半（向上取整）；持物时向该格放 1 个。
    pub fn right_click_slot(&mut self, area: SlotArea, idx: usize) -> bool {
        let Some(clicked) = self.slot(area, idx) else { return false };
        match self.cursor {
            None => {
                if clicked.is_empty() {
                    return false;
                }
                let take = (clicked.count + 1) / 2;
                let rest = clicked.count - take;
                *self.slot_mut(area, idx).unwrap() = ItemStack::new(clicked.block, rest);
                self.cursor = Some(ItemStack::new(clicked.block, take));
                true
            }
            Some(held) => {
                if clicked.is_empty() || (clicked.block == held.block && clicked.count < STACK_LIMIT) {
                    *self.slot_mut(area, idx).unwrap() = ItemStack::new(held.block, clicked.count + 1);
                    let rest = held.count - 1;
                    self.cursor = if rest == 0 { None } else { Some(ItemStack::new(held.block, rest)) };
                    true
                } else {
                    false
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_inventory_has_five_stacks() {
        let inv = Inventory::starting();
        assert_eq!(inv.hotbar[0], ItemStack::new(BlockId::Dirt, 64));
        assert_eq!(inv.hotbar[4], ItemStack::new(BlockId::Ladder, 64));
        assert!(inv.hotbar[5].is_empty());
        assert!(inv.backpack.iter().all(|s| s.is_empty()));
    }

    #[test]
    fn add_mined_respects_stack_limit_and_total_capacity() {
        let mut inv = Inventory::starting();
        // 初始 5 个方块堆共 320，整个背包总空余容量为 36×999 - 320 = 35644。
        let total_free: u32 = inv
            .hotbar
            .iter()
            .chain(inv.backpack.iter())
            .map(|s| (STACK_LIMIT - s.count) as u32)
            .sum();
        assert_eq!(total_free, (HOTBAR_SLOTS + BACKPACK_SLOTS) as u32 * STACK_LIMIT as u32 - 320);

        // 单格上限 999：先填满已有 Stone 堆/空格；满后返回剩余数量。
        let mut overflow = 0u32;
        let mut remaining = total_free;
        while remaining > 0 {
            let batch = remaining.min(STACK_LIMIT as u32) as u16;
            overflow += inv.add_mined(BlockId::Stone, batch) as u32;
            remaining -= batch as u32;
        }
        assert!(overflow > 0, "36×999 exceeds u16::MAX, so later batches must overflow");
        let stone_stored: u32 = inv
            .hotbar
            .iter()
            .chain(inv.backpack.iter())
            .filter(|s| s.block == BlockId::Stone)
            .map(|s| s.count as u32)
            .sum::<u32>();
        assert_eq!(stone_stored, total_free - overflow, "accepted + returned = total capacity");
        assert_eq!(stone_stored, 30969);
        assert_eq!(inv.count_of(BlockId::Dirt), 64, "initial stacks are preserved");
        assert!(inv.hotbar.iter().chain(inv.backpack.iter()).all(|s| s.count <= STACK_LIMIT));

        // 把余下未满格逐格补满（Dirt/Wood 合并已有堆，其他方块占空格），再接收时应原样退还。
        let filler = [BlockId::Dirt, BlockId::Wood, BlockId::Plank, BlockId::Ladder, BlockId::Cobble];
        for _ in 0..(HOTBAR_SLOTS + BACKPACK_SLOTS) {
            for &b in &filler {
                inv.add_mined(b, STACK_LIMIT);
            }
        }
        assert!(inv.hotbar.iter().chain(inv.backpack.iter()).all(|s| s.count == STACK_LIMIT),
            "all 36 slots should be full");
        assert_eq!(inv.add_mined(BlockId::Stone, 7), 7);
        assert_eq!(inv.add_mined(BlockId::Dirt, 7), 7);
        assert_eq!(inv.add_mined(BlockId::Air, 5), 0);
        assert_eq!(inv.add_mined(BlockId::Dirt, 0), 0);
    }

    #[test]
    fn add_mined_fills_hotbar_before_backpack() {
        let mut inv = Inventory::starting();
        // 先腾空 hotbar，让 backpack 保持完全空白，验证 hotbar 优先。
        for s in inv.hotbar.iter_mut() {
            *s = ItemStack::new(BlockId::Air, 0);
        }
        for _ in 0..HOTBAR_SLOTS {
            assert_eq!(inv.add_mined(BlockId::Stone, STACK_LIMIT), 0);
            assert!(inv.backpack.iter().all(|s| s.is_empty()), "backpack must stay empty until hotbar is full");
        }
        assert_eq!(inv.add_mined(BlockId::Stone, STACK_LIMIT), 0);
        assert_eq!(inv.backpack.iter().filter(|s| s.block == BlockId::Stone).count(), 1,
            "overflow should reach backpack");
    }
    #[test]
    fn swap_and_move_between_preserve_item_count() {
        let mut inv = Inventory::starting();
        assert!(inv.swap_slot(SlotArea::Hotbar, 0, SlotArea::Backpack, 3));
        assert_eq!(inv.hotbar[0].block, BlockId::Air);
        assert_eq!(inv.backpack[3], ItemStack::new(BlockId::Dirt, 64));
        assert!(inv.move_between(SlotArea::Backpack, 3, SlotArea::Hotbar, 0));
        assert_eq!(inv.hotbar[0], ItemStack::new(BlockId::Dirt, 64));
        assert!(inv.backpack[3].is_empty());
    }

    #[test]
    fn consume_selected_and_refill_from_backpack() {
        let mut inv = Inventory::starting();
        assert!(inv.consume_selected(BlockId::Dirt, 10));
        assert_eq!(inv.hotbar[0].count, 54);
        assert!(inv.consume_selected(BlockId::Dirt, 54));
        assert!(inv.hotbar[0].is_empty());
        assert!(!inv.refill_selected_from_backpack());
        inv.backpack[2] = ItemStack::new(BlockId::Cobble, 15);
        assert!(inv.refill_selected_from_backpack());
        assert_eq!(inv.selected_stack(), Some(ItemStack::new(BlockId::Cobble, 15)));
        assert!(inv.backpack[2].is_empty());
    }

    #[test]
    fn click_slot_picks_up_merges_and_swaps() {
        let mut inv = Inventory::starting();
        // 空手拿起 hotbar[0] 的 Dirt 64。
        assert!(inv.click_slot(SlotArea::Hotbar, 0));
        assert_eq!(inv.cursor, Some(ItemStack::new(BlockId::Dirt, 64)));
        assert_eq!(inv.hotbar[0], ItemStack::default());
        // 持 Dirt 点不同物品（hotbar[1] 的 Plank 64）：交换两堆。
        assert!(inv.click_slot(SlotArea::Hotbar, 1));
        assert_eq!(inv.cursor, Some(ItemStack::new(BlockId::Plank, 64)));
        assert_eq!(inv.hotbar[1], ItemStack::new(BlockId::Dirt, 64));
        // 持 Plank 点空格 hotbar[0]：放下。
        assert!(inv.click_slot(SlotArea::Hotbar, 0));
        assert_eq!(inv.hotbar[0], ItemStack::new(BlockId::Plank, 64));
        assert_eq!(inv.cursor, None);
        // 空手拿起 hotbar[0] 的 Plank，移动到背包空格。
        assert!(inv.click_slot(SlotArea::Hotbar, 0));
        assert!(inv.click_slot(SlotArea::Backpack, 0));
        assert_eq!(inv.hotbar[0], ItemStack::default());
        assert_eq!(inv.backpack[0], ItemStack::new(BlockId::Plank, 64));
        assert_eq!(inv.cursor, None);
        // 合并：背包已有 30 Plank，持 64 Plank 点击后合并为 94。
        inv.backpack[1] = ItemStack::new(BlockId::Plank, 30);
        assert!(inv.click_slot(SlotArea::Backpack, 0));
        assert!(inv.click_slot(SlotArea::Backpack, 1));
        assert_eq!(inv.backpack[1], ItemStack::new(BlockId::Plank, 94));
        assert_eq!(inv.cursor, None);
        assert_eq!(inv.backpack[0], ItemStack::default());
    }
    #[test]
    fn toggle_open_returns_cursor_item_when_closing() {
        let mut inv = Inventory::starting();
        assert!(inv.toggle_open());
        assert!(inv.click_slot(SlotArea::Hotbar, 0));
        assert!(!inv.toggle_open());
        assert_eq!(inv.cursor, None);
        assert_eq!(inv.hotbar[0], ItemStack::new(BlockId::Dirt, 64));
        assert!(!inv.open);
    }
}
// 当前测试断言与 add_item / click_slot 语义一致。
