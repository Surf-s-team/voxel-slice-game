//! 玩家背包存档数据结构（与 `game::inventory` 的纯逻辑层对应）。
//! 放在 core_gen 中，使存档编解码不依赖 game/winit 等平台 crate。

use core_world::BlockId;

/// 快捷栏格数。
pub const HOTBAR_SLOTS: usize = 9;
/// 背包格数。
pub const BACKPACK_SLOTS: usize = 27;
/// 单格堆叠上限。
pub const STACK_LIMIT: u16 = 999;

/// 一格物品堆：`block == Air` 表示空格，此时 `count` 恒为 0。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub block: BlockId,
    pub count: u16,
}

impl Default for ItemStack {
    fn default() -> Self {
        Self { block: BlockId::Air, count: 0 }
    }
}

impl ItemStack {
    pub fn new(block: BlockId, count: u16) -> Self {
        if block == BlockId::Air || count == 0 {
            Self { block: BlockId::Air, count: 0 }
        } else {
            Self { block, count: count.min(STACK_LIMIT) }
        }
    }

    pub fn is_empty(self) -> bool {
        self.block == BlockId::Air || self.count == 0
    }
}

/// 序列化用的背包快照：固定 9 + 27 格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InventorySave {
    pub hotbar: [ItemStack; HOTBAR_SLOTS],
    pub backpack: [ItemStack; BACKPACK_SLOTS],
}

impl Default for InventorySave {
    fn default() -> Self {
        Self::starting()
    }
}

/// 新玩家初始背包：5 格各 64 个基础方块，其余为空。
pub fn starting_inventory() -> InventorySave {
    let mut inv = InventorySave {
        hotbar: [ItemStack::default(); HOTBAR_SLOTS],
        backpack: [ItemStack::default(); BACKPACK_SLOTS],
    };
    inv.hotbar[0] = ItemStack::new(BlockId::Dirt, 64);
    inv.hotbar[1] = ItemStack::new(BlockId::Plank, 64);
    inv.hotbar[2] = ItemStack::new(BlockId::Wood, 64);
    inv.hotbar[3] = ItemStack::new(BlockId::Cobble, 64);
    inv.hotbar[4] = ItemStack::new(BlockId::Ladder, 64);
    inv
}

impl InventorySave {
    pub fn starting() -> Self {
        starting_inventory()
    }

    /// 把物品堆编码为 4 字节（u16 block raw, u16 count）。
    pub fn encode_into(self, buf: &mut Vec<u8>) {
        for s in self.hotbar.iter().chain(self.backpack.iter()) {
            let raw: u16 = if s.is_empty() { 0 } else { s.block as u16 };
            let count: u16 = if s.is_empty() { 0 } else { s.count.min(STACK_LIMIT) };
            buf.extend_from_slice(&raw.to_le_bytes());
            buf.extend_from_slice(&count.to_le_bytes());
        }
    }

    /// 从字节流读取 9 + 27 格（恰好 144 字节）。
    pub fn decode_from(data: &[u8], off: &mut usize) -> Option<Self> {
        let mut read_stack = || -> Option<ItemStack> {
            let raw = u16::from_le_bytes(data.get(*off..*off + 2)?.try_into().ok()?);
            *off += 2;
            let count = u16::from_le_bytes(data.get(*off..*off + 2)?.try_into().ok()?);
            *off += 2;
            Some(ItemStack::new(BlockId::from_raw(raw), count))
        };
        let mut hotbar = [ItemStack::default(); HOTBAR_SLOTS];
        for s in &mut hotbar {
            *s = read_stack()?;
        }
        let mut backpack = [ItemStack::default(); BACKPACK_SLOTS];
        for s in &mut backpack {
            *s = read_stack()?;
        }
        Some(Self { hotbar, backpack })
    }
}
