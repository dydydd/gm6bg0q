// SPDX-License-Identifier: GPL-2.0-only OR GPL-3.0-only
//! Same single-zone color sequence for the GUI preview and the CLI.
//! This module has no I/O. Colors are always nonzero after EC quantization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    Breathe,
    Fade,
    Cycle,
}

impl Pattern {
    pub fn name(self) -> &'static str {
        match self {
            Self::Breathe => "breathe",
            Self::Fade => "fade",
            Self::Cycle => "cycle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effect {
    pub pattern: Pattern,
    base: u32,
    second: u32,
    seconds: u32,
}

fn quantized(color: u32) -> [u8; 3] {
    let [_, r, g, b] = color.to_be_bytes();
    [r, g, b].map(|v| (u16::from(v) * 50 / 255) as u8)
}

fn interpolate(a: u32, b: u32, t: f64) -> u32 {
    let mut result = [0; 4];
    for (i, byte) in result.iter_mut().enumerate().skip(1) {
        let x = f64::from(a.to_be_bytes()[i]);
        let y = f64::from(b.to_be_bytes()[i]);
        *byte = (x + (y - x) * t).round() as u8;
    }
    u32::from_be_bytes(result)
}

impl Effect {
    pub fn new(pattern: Pattern, base: u32, second: u32, seconds: u32) -> Option<Self> {
        if !(5..=120).contains(&seconds)
            || [base, second]
                .into_iter()
                .any(|c| c > 0xffffff || quantized(c) == [0; 3])
        {
            return None;
        }

        if pattern == Pattern::Breathe && quantized(base).into_iter().max()? < 2 {
            return None;
        }
        let effect = Self {
            pattern,
            base,
            second,
            seconds,
        };
        (pattern != Pattern::Fade || !effect.same_output(base, second)).then_some(effect)
    }
    pub fn base(self) -> u32 {
        self.base
    }
    pub fn seconds(self) -> u32 {
        self.seconds
    }
    pub fn arguments(self) -> Vec<String> {
        vec![
            "rgb-effect".into(),
            self.pattern.name().into(),
            format!("{:06x}", self.base),
            format!("{:06x}", self.second),
            self.seconds.to_string(),
        ]
    }
    pub fn frame(self, ms: u64) -> u32 {
        if ms >= u64::from(self.seconds) * 1000 {
            return self.base;
        }
        let phase = (ms % 12000) as f64 / 12000.;
        let mix = (1. - (phase * std::f64::consts::TAU).cos()) * 0.5;
        let color = match self.pattern {
            Pattern::Breathe => interpolate(self.base, 0, 0.9 * mix),
            Pattern::Fade => interpolate(self.base, self.second, mix),
            Pattern::Cycle => {
                let wheel = [
                    0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000,
                ];
                let sector = (ms % 12000 / 2000) as usize;
                interpolate(wheel[sector], wheel[sector + 1], (ms % 2000) as f64 / 2000.)
            }
        };
        if quantized(color) != [0; 3] {
            return color;
        }
        let mut bytes = color.to_be_bytes();
        let strongest = (1..=3).max_by_key(|&i| bytes[i]).unwrap();
        bytes[strongest] = 6;
        u32::from_be_bytes(bytes)
    }
    pub fn same_output(self, a: u32, b: u32) -> bool {
        quantized(a) == quantized(b)
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Pattern::*, quantized};
    #[test]
    fn periods_and_static_final_color() {
        for pattern in [Breathe, Fade, Cycle] {
            let effect = Effect::new(pattern, 0x1090ee, 0x55aa33, 24).unwrap();
            assert_eq!(effect.frame(0), effect.frame(12000));
            assert_eq!(effect.frame(24000), 0x1090ee);
            assert_ne!(effect.frame(0), effect.frame(6000));
            assert_eq!(effect.arguments()[1], pattern.name());
            assert_eq!(effect.seconds(), 24);
            assert!(effect.same_output(0xff0000, 0xff0001));
            assert_eq!(effect.frame(24000), effect.base());
        }
        assert_eq!(
            Effect::new(Fade, 0xff, 0xff00, 12).unwrap().frame(6000),
            0xff00
        );
        assert_eq!(
            Effect::new(Cycle, 0xff, 0xff00, 12).unwrap().frame(4000),
            0xff00
        );
    }
    #[test]
    fn no_black_frames_and_reject_unobservable_effects() {
        for effect in [
            Effect::new(Breathe, 11, 6, 12),
            Effect::new(Fade, 6, 0x600, 12),
            Effect::new(Cycle, 6, 6, 12),
        ] {
            let effect = effect.unwrap();
            for ms in (0..=12000).step_by(17) {
                assert_ne!(quantized(effect.frame(ms)), [0; 3]);
            }
        }
        for (a, b, t) in [
            (0, 0xff, 12),
            (0xffffff, 0x1000000, 12),
            (0xff, 0xff00, 4),
            (0xff, 0xff00, 121),
            (6, 7, 12),
        ] {
            assert!(Effect::new(Fade, a, b, t).is_none());
        }
        assert!(Effect::new(Breathe, 6, 6, 12).is_none());
        assert!(Effect::new(Cycle, 6, 6, 120).is_some());
    }
}
