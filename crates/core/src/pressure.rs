//! How the machine is doing right now, in four colours.
//!
//! Two numbers are kept apart on purpose. *Demand* is what everything on the machine asked for, and it decides who
//! starts. *Level* is the kernel's own percentage, and it only slows things down: it counts memory in active use as
//! available, so it is not "free memory" and must never be shown as that.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::units::MB;
use crate::{Millis, SECOND};

/// One look at the machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub ram: u64,
    /// Anonymous memory without the purgeable part, plus wired memory, plus the original size of what is compressed.
    pub demand: u64,
    /// The kernel's percentage: `kern.memorystatus_level` on macOS.
    pub level: u8,
    pub swap: u64,
    pub disk_free: u64,
    pub disk_total: u64,
    /// The machine is slowing itself down because of heat.
    pub hot: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    /// Work may start.
    #[default]
    Green,
    /// Nothing new starts.
    Yellow,
    /// Work is paused.
    Orange,
    /// Work is ended and put back in line.
    Red,
}

const GREEN_FROM: u8 = 50;
const YELLOW_BELOW: u8 = 45;
const ORANGE_BELOW: u8 = 40;
const RED_BELOW: u8 = 36;
/// How long the level must stay under the red mark. A single dip is common while a large file is read.
const RED_AFTER: Millis = 5 * SECOND;
/// Swap is steady when it has not grown by more than `SWAP_NOISE` in this window.
const SWAP_WINDOW: Millis = 60 * SECOND;
const SWAP_NOISE: u64 = 128 * MB;

/// Turns readings into a colour, with a gap between going up and coming down so that it does not flicker.
#[derive(Clone, Debug, Default)]
pub struct Gauge {
    color: Color,
    low_since: Option<Millis>,
    swap: VecDeque<(Millis, u64)>,
}

impl Gauge {
    pub fn color(&self) -> Color {
        self.color
    }

    pub fn swap_is_growing(&self) -> bool {
        let Some(&(_, latest)) = self.swap.back() else { return false };
        let least = self.swap.iter().map(|&(_, used)| used).min().unwrap_or(latest);
        latest - least > SWAP_NOISE
    }

    pub fn read(&mut self, now: Millis, reading: &Reading) -> Color {
        self.swap.push_back((now, reading.swap));
        while self.swap.front().is_some_and(|&(at, _)| now.saturating_sub(at) > SWAP_WINDOW) {
            self.swap.pop_front();
        }
        let level = reading.level;
        let long_low = if level < RED_BELOW {
            now.saturating_sub(*self.low_since.get_or_insert(now)) >= RED_AFTER
        } else {
            self.low_since = None;
            false
        };
        let was = self.color;
        self.color = if long_low || (was == Color::Red && level < ORANGE_BELOW) {
            Color::Red
        } else if level < ORANGE_BELOW || (was >= Color::Orange && level < YELLOW_BELOW) {
            Color::Orange
        } else if level < YELLOW_BELOW || self.swap_is_growing() || (was >= Color::Yellow && level < GREEN_FROM) {
            Color::Yellow
        } else {
            Color::Green
        };
        self.color
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(gauge: &mut Gauge, seconds: u64, level: u8) -> Color {
        gauge.read(seconds * SECOND, &Reading { level, ..Reading::default() })
    }

    #[test]
    fn it_goes_up_at_once_and_comes_down_with_a_margin() {
        let mut gauge = Gauge::default();
        assert_eq!(at(&mut gauge, 0, 80), Color::Green);
        assert_eq!(at(&mut gauge, 1, 46), Color::Green, "between the marks nothing changes");
        assert_eq!(at(&mut gauge, 2, 44), Color::Yellow);
        assert_eq!(at(&mut gauge, 3, 48), Color::Yellow, "between the marks nothing changes");
        assert_eq!(at(&mut gauge, 4, 50), Color::Green);
        assert_eq!(at(&mut gauge, 5, 39), Color::Orange);
        assert_eq!(at(&mut gauge, 6, 42), Color::Orange);
        assert_eq!(at(&mut gauge, 7, 45), Color::Yellow);
    }

    #[test]
    fn red_needs_five_seconds_in_a_row() {
        let mut gauge = Gauge::default();
        assert_eq!(at(&mut gauge, 0, 30), Color::Orange);
        assert_eq!(at(&mut gauge, 4, 30), Color::Orange);
        assert_eq!(at(&mut gauge, 5, 37), Color::Orange);
        assert_eq!(at(&mut gauge, 6, 30), Color::Orange, "the count starts again");
        assert_eq!(at(&mut gauge, 11, 30), Color::Red);
        assert_eq!(at(&mut gauge, 12, 39), Color::Red);
        assert_eq!(at(&mut gauge, 13, 40), Color::Orange);
    }

    #[test]
    fn growing_swap_is_yellow_until_it_has_been_steady_for_a_minute() {
        let mut gauge = Gauge::default();
        let mut read = |seconds: u64, swap: u64| {
            gauge.read(seconds * SECOND, &Reading { level: 90, swap: swap * MB, ..Reading::default() })
        };
        assert_eq!(read(0, 4_000), Color::Green, "swap that was already there is not growth");
        assert_eq!(read(10, 4_100), Color::Green, "small changes are noise");
        assert_eq!(read(20, 4_300), Color::Yellow);
        assert_eq!(read(60, 4_300), Color::Yellow);
        assert_eq!(read(81, 4_300), Color::Green);
        assert_eq!(read(90, 1_000), Color::Green, "swap going down is good news");
    }
}
