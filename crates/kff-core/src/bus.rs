//! C64 expansion port control signals, cartridge modes, and PAL/NTSC timing calculations.
//!
//! Pinned to `firmware/stm32f4xx/c64_interface.{h,c}` @ `c531db3779295cda2582294aabb6c3ff654b1e48`.

/// Bitmasks on STM32 `GPIOA->IDR` for C64 control bus and cartridge buttons.
pub mod ctrl {
    /// `R/W` line on `PA0` (`1` = C64 read, `0` = C64 write).
    pub const WRITE: u32 = 1 << 0;
    /// `/IO1` (`$DE00..$DEFF`, active low) on `PA1`.
    pub const IO1: u32 = 1 << 1;
    /// `/IO2` (`$DF00..$DFFF`, active low) on `PA2`.
    pub const IO2: u32 = 1 << 2;
    /// `BA` (Bus Available, `1` = CPU owns bus, `0` = VIC-II badline) on `PA3`.
    pub const BA: u32 = 1 << 3;
    /// Physical Menu button (active high) on `PA4`.
    pub const MENU_BTN: u32 = 1 << 4;
    /// Physical Special/Freeze button (active high) on `PA5`.
    pub const SPECIAL_BTN: u32 = 1 << 5;
    /// `/ROML` (`$8000..$9FFF`, active low) on `PA6`.
    pub const ROML: u32 = 1 << 6;
    /// `/ROMH` (`$A000..$BFFF` or `$E000..$FFFF`, active low) on `PA7`.
    pub const ROMH: u32 = 1 << 7;
}

/// C64 expansion port `/EXROM` and `/GAME` cartridge mapping state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CartMode {
    /// `/EXROM=1, /GAME=1` — Cartridge disabled (normal C64 memory map).
    None,
    /// `/EXROM=0, /GAME=1` — 8 KB ROM at `$8000..$9FFF`.
    Mode8k,
    /// `/EXROM=0, /GAME=0` — 16 KB ROM at `$8000..$BFFF`.
    Mode16k,
    /// `/EXROM=1, /GAME=0` — Ultimax mode (`$8000..$9FFF` ROML, `$E000..$FFFF` ROMH).
    Ultimax,
}

/// Cartridge control update requested by a mapper during a bus cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CartControlUpdate {
    pub mode: CartMode,
    pub led_on: bool,
}

/// Detected C64 video/clock standard derived from `TIM1->CCR1` (`PHI2` period in 168 MHz ticks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStandard {
    /// NTSC C64 (~1.023 MHz, `TIM1->CCR1` typically 161..=164, `< 167`).
    Ntsc,
    /// PAL C64 (~0.985 MHz, `TIM1->CCR1` typically 168..=169, `>= 167`).
    Pal,
}

/// Valid `TIM1->CCR1` range (168 MHz ticks per `PHI2` cycle) for lock detection.
pub const VALID_PHI2_MIN_TICKS: u16 = 160;
pub const VALID_PHI2_MAX_TICKS: u16 = 170;
pub const NTSC_THRESHOLD_TICKS: u16 = 167;

/// Allowed user `phi2_offset` adjustment range (in 168 MHz CPU cycles).
pub const PHI2_OFFSET_MIN: i8 = -20;
pub const PHI2_OFFSET_MAX: i8 = 20;

/// Lead time (in 168 MHz cycles) before `phi2_low` (`DWT->COMP1`) at which C64 CPU
/// write data (`D0..D7`) is sampled.
///
/// Sampling at `phi2_low - WRITE_SAMPLE_LEAD` (~145 PAL / ~139 NTSC ticks) sits well
/// past the MOS 6510/8500 write data delay (`t_MDS` <= 200-225 ns) while staying safely
/// before the `PHI2` falling edge and leaving ~80 cycles for `on_write`.
pub const WRITE_SAMPLE_LEAD: u32 = 8;

/// Cycle-accurate `TIM1`/`DWT` timing points for the IRQ-driven CPU bus handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusTiming {
    pub ccr3_irq: u32,
    pub phi2_high: u32,
    pub phi2_low: u32,
    pub comp2_offset: u32,
}

impl BusTiming {
    /// Returns the `DWT->CYCCNT` target for latching C64 write data (`D0..D7`).
    #[inline(always)]
    pub const fn phi2_write_sample(&self) -> u32 {
        self.phi2_low - WRITE_SAMPLE_LEAD
    }
}

pub const fn is_valid_phi2_period(ccr1_ticks: u16) -> bool {
    ccr1_ticks >= VALID_PHI2_MIN_TICKS && ccr1_ticks <= VALID_PHI2_MAX_TICKS
}

pub const fn classify_video_standard(ccr1_ticks: u16) -> VideoStandard {
    if ccr1_ticks < NTSC_THRESHOLD_TICKS {
        VideoStandard::Ntsc
    } else {
        VideoStandard::Pal
    }
}

/// Classifies PAL vs NTSC from the rounded mean of `sample_count` valid `TIM1->CCR1` readings.
///
/// Returns `None` when `sample_count == 0`. Averaging prevents FPGA C64s whose `PHI2` jitters
/// across the 167-tick boundary from misclassifying PAL as NTSC on a single short cycle.
pub const fn classify_mean_phi2_period(ccr1_sum: u32, sample_count: u32) -> Option<VideoStandard> {
    if sample_count == 0 {
        return None;
    }
    let mean = (ccr1_sum.saturating_add(sample_count / 2) / sample_count) as u16;
    Some(classify_video_standard(mean))
}

/// Number of consecutive opposing valid `TIM1->CCR1` polls required before switching video
/// standard live (~1-2 ms in thread mode), filtering out single-cycle clock jitter while
/// locking quickly onto a real PAL/NTSC clock reconfiguration (e.g., Commodore 64 Ultimate).
pub const VIDEO_STD_HYSTERESIS_POLLS: u16 = 1024;

/// Hysteresis tracker that detects live PAL <-> NTSC clock transitions without reacting to
/// transient `PHI2` jitter or out-of-range PLL re-lock glitches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockStandardTracker {
    current: VideoStandard,
    mismatch_streak: u16,
}

impl ClockStandardTracker {
    pub const fn new(initial: VideoStandard) -> Self {
        Self {
            current: initial,
            mismatch_streak: 0,
        }
    }

    #[inline(always)]
    pub const fn current(&self) -> VideoStandard {
        self.current
    }

    /// Explicitly sets the tracked standard (e.g., after a bus restore or post-reset recalibration)
    /// and resets any in-progress hysteresis streak.
    pub fn reset(&mut self, std: VideoStandard) {
        self.current = std;
        self.mismatch_streak = 0;
    }

    /// Feeds one live `TIM1->CCR1` reading. Returns `Some(new_std)` only when `new_std` has been
    /// observed continuously for [`VIDEO_STD_HYSTERESIS_POLLS`] valid readings.
    #[inline]
    pub fn observe(&mut self, ccr1_ticks: u16) -> Option<VideoStandard> {
        if !is_valid_phi2_period(ccr1_ticks) {
            return None;
        }
        let live_std = classify_video_standard(ccr1_ticks);
        if live_std != self.current {
            self.mismatch_streak = self.mismatch_streak.saturating_add(1);
            if self.mismatch_streak >= VIDEO_STD_HYSTERESIS_POLLS {
                self.current = live_std;
                self.mismatch_streak = 0;
                return Some(live_std);
            }
        } else {
            self.mismatch_streak = 0;
        }
        None
    }
}

pub const fn clamp_phi2_offset(offset: i8) -> i8 {
    if offset > PHI2_OFFSET_MAX {
        PHI2_OFFSET_MAX
    } else if offset < PHI2_OFFSET_MIN {
        PHI2_OFFSET_MIN
    } else {
        offset
    }
}

/// Computes `TIM1->CCR3` and `DWT->COMP0..2` cycle targets for the IRQ-driven bus handler.
/// Values pinned to `firmware/stm32f4xx/c64_interface.h:121-128`.
pub const fn compute_bus_timing(std: VideoStandard, phi2_offset: i8) -> BusTiming {
    let off = clamp_phi2_offset(phi2_offset) as i32;
    let (base_high, base_int, base_low) = match std {
        VideoStandard::Ntsc => (98i32, 98 - 42, 147i32),
        VideoStandard::Pal => (102i32, 102 - 43, 153i32),
    };
    BusTiming {
        ccr3_irq: (base_int + off) as u32,
        phi2_high: (base_high + off) as u32,
        phi2_low: (base_low + off) as u32,
        comp2_offset: (-off) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_pal_and_ntsc_periods() {
        assert!(!is_valid_phi2_period(159));
        assert!(is_valid_phi2_period(160));
        assert!(is_valid_phi2_period(170));
        assert!(!is_valid_phi2_period(171));

        assert_eq!(classify_video_standard(163), VideoStandard::Ntsc);
        assert_eq!(classify_video_standard(166), VideoStandard::Ntsc);
        assert_eq!(classify_video_standard(167), VideoStandard::Pal);
        assert_eq!(classify_video_standard(169), VideoStandard::Pal);
    }

    #[test]
    fn computes_exact_kff_timing_with_clamped_offset() {
        let pal = compute_bus_timing(VideoStandard::Pal, 0);
        assert_eq!(pal.ccr3_irq, 59);
        assert_eq!(pal.phi2_high, 102);
        assert_eq!(pal.phi2_low, 153);

        let ntsc = compute_bus_timing(VideoStandard::Ntsc, 0);
        assert_eq!(ntsc.ccr3_irq, 56);
        assert_eq!(ntsc.phi2_high, 98);
        assert_eq!(ntsc.phi2_low, 147);

        let clamped_hi = compute_bus_timing(VideoStandard::Pal, 99);
        assert_eq!(clamped_hi.phi2_high, 122);
        let clamped_lo = compute_bus_timing(VideoStandard::Ntsc, -99);
        assert_eq!(clamped_lo.phi2_high, 78);
    }

    #[test]
    fn write_sample_point_sits_after_phi2_high_and_before_phi2_low() {
        for std in [VideoStandard::Pal, VideoStandard::Ntsc] {
            for off in [PHI2_OFFSET_MIN, 0, PHI2_OFFSET_MAX] {
                let t = compute_bus_timing(std, off);
                let ws = t.phi2_write_sample();
                assert!(ws > t.phi2_high + 30, "write sample too close to phi2_high");
                assert!(ws < t.phi2_low, "write sample must precede phi2_low");
            }
        }
    }

    #[test]
    fn mean_classification_tolerates_jitter_dips_across_boundary() {
        // Zero sample count must return None without dividing by zero.
        assert_eq!(classify_mean_phi2_period(0, 0), None);
        assert_eq!(classify_mean_phi2_period(168, 0), None);

        // 250 PAL samples at 168 + 6 jitter dips at 166 -> mean = 167.95 -> rounds to 168 (PAL)
        let pal_sum = 250 * 168 + 6 * 166;
        assert_eq!(
            classify_mean_phi2_period(pal_sum, 256),
            Some(VideoStandard::Pal)
        );

        // 256 NTSC samples at 163 -> NTSC
        assert_eq!(
            classify_mean_phi2_period(256 * 163, 256),
            Some(VideoStandard::Ntsc)
        );
    }

    #[test]
    fn clock_standard_tracker_filters_jitter_and_switches_on_sustained_change() {
        let mut tracker = ClockStandardTracker::new(VideoStandard::Pal);

        // Occasional dips to 166 (< 167) on a PAL clock must never trigger a switch.
        for _ in 0..10 {
            for _ in 0..50 {
                assert_eq!(tracker.observe(166), None);
            }
            assert_eq!(tracker.observe(168), None);
        }
        assert_eq!(tracker.current(), VideoStandard::Pal);

        // Out-of-range PLL glitch samples are ignored without flipping the standard.
        assert_eq!(tracker.observe(0x0085), None);
        assert_eq!(tracker.observe(0x0F6E), None);
        assert_eq!(tracker.current(), VideoStandard::Pal);

        // Sustained NTSC (163) switches cleanly on the 1024th consecutive valid reading.
        for _ in 0..(VIDEO_STD_HYSTERESIS_POLLS - 1) {
            assert_eq!(tracker.observe(163), None);
        }
        assert_eq!(tracker.observe(163), Some(VideoStandard::Ntsc));
        assert_eq!(tracker.current(), VideoStandard::Ntsc);

        // Sustained PAL (168) switches back to PAL.
        for _ in 0..(VIDEO_STD_HYSTERESIS_POLLS - 1) {
            assert_eq!(tracker.observe(168), None);
        }
        assert_eq!(tracker.observe(168), Some(VideoStandard::Pal));
        assert_eq!(tracker.current(), VideoStandard::Pal);
    }
}
