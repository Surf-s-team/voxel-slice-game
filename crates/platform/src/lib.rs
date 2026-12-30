//! 平台抽象：统一的动作枚举 + 确定性时间累加器。
//! 桌面键鼠、移动触屏、手柄都映射到同一组 Action，游戏逻辑零平台分支。

pub const SIM_HZ: u32 = 60;
pub const SIM_DT_NS: u64 = 1_000_000_000 / SIM_HZ as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    Jump,
    Interact,
    Mine,
    Place,
    ToggleSliceMode,
    RotateFacing,
    SliceUp,
    SliceDown,
    SelectPrev,
    SelectNext,
    Inventory,
    Pause,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputState {
    pub bits: u64,
    pub pressed: u64,
}

impl InputState {
    pub fn is_down(&self, a: Action) -> bool {
        self.bits & (1u64 << (a as u64)) != 0
    }
    pub fn just_pressed(&self, a: Action) -> bool {
        self.pressed & (1u64 << (a as u64)) != 0
    }
}

/// 将按键状态增量合并成帧输入；pressed 仅在由松开变为按下时置位。
pub fn merge_input(prev: InputState, down: &[Action]) -> InputState {
    let mut bits = 0u64;
    for &a in down {
        bits |= 1u64 << (a as u64);
    }
    let rising = bits & !prev.bits;
    InputState { bits, pressed: rising }
}

/// 固定步长时间累加器，玩家物理 60Hz；渲染帧率可任意。
#[derive(Default)]
pub struct FrameClock {
    acc_ns: u64,
    max_steps: u32,
}

impl FrameClock {
    pub fn new() -> Self {
        Self { acc_ns: 0, max_steps: 5 }
    }
    pub fn advance(&mut self, delta_ns: u64) -> u32 {
        self.acc_ns = self.acc_ns.saturating_add(delta_ns);
        let mut steps = 0;
        while self.acc_ns >= SIM_DT_NS && steps < self.max_steps {
            self.acc_ns -= SIM_DT_NS;
            steps += 1;
        }
        if steps == self.max_steps {
            self.acc_ns = self.acc_ns.min(SIM_DT_NS - 1);
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rising_edge_only_once() {
        let s0 = merge_input(InputState::default(), &[Action::ToggleSliceMode]);
        assert!(s0.just_pressed(Action::ToggleSliceMode));
        let s1 = merge_input(s0, &[Action::ToggleSliceMode]);
        assert!(!s1.just_pressed(Action::ToggleSliceMode));
        let s2 = merge_input(s1, &[]);
        assert!(!s2.is_down(Action::ToggleSliceMode));
        let s3 = merge_input(s2, &[Action::ToggleSliceMode]);
        assert!(s3.just_pressed(Action::ToggleSliceMode));
    }

    #[test]
    fn frame_clock_caps_catchup() {
        let mut c = FrameClock::new();
        assert_eq!(c.advance(SIM_DT_NS * 20), 5);
        assert_eq!(c.advance(SIM_DT_NS), 1);
    }
}
