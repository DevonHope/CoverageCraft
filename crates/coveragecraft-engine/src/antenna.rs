//! Antenna patterns: how much weaker a device sends in each direction than in its strongest one,
//! and how the device is mounted.
//!
//! A device has a face (the side away from what it is mounted on), a top and a left side (the
//! left of someone standing behind it, looking the way it faces). Its pattern is two cuts, each a
//! full circle of evenly spaced values that starts at the face:
//!
//! - `across`: face → left → back → right;
//! - `updown`: face → top → back → bottom.
//!
//! Between samples a cut is linear in dB. A direction θ off the face, turned φ from the left side
//! toward the top, gets `cos²φ · across(θ) + sin²φ · updown(θ)`, each cut read on the direction's
//! side of it. That is each cut exactly where the direction lies on it, exact everywhere for a
//! pattern that is the same all round the face, and continuous but for what the cuts differ by
//! at the face and the back, which both pass through ([`MAX_MISMATCH_DB`]). Elsewhere it is an
//! estimate: two cuts don't say what happens between them.

use std::sync::Arc;

use crate::materials::Band;
use crate::viewpoint::{Basis, cross, dot};

/// The fewest and the most values a cut has.
pub const MIN_SAMPLES: usize = 4;
pub const MAX_SAMPLES: usize = 360;
/// The largest value a cut may hold, either way (dB).
pub const MAX_DB: f64 = 100.0;
/// The most the two cuts may differ at the face and at the back (dB).
pub const MAX_MISMATCH_DB: f64 = 3.0;

/// A pattern in one band: dB relative to its strongest direction (0 or less).
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    across: Vec<f64>,
    updown: Vec<f64>,
}

/// `cut` at `turn` (a share of the circle, 0 to 1), linear between its samples.
fn read(cut: &[f64], turn: f64) -> f64 {
    let n = cut.len().max(1);
    let x = turn.rem_euclid(1.0) * n as f64;
    let i = x.floor();
    let at = |k: usize| cut.get(k % n).copied().unwrap_or(0.0);
    let (a, b) = (at(i as usize), at(i as usize + 1));
    a + (b - a) * (x - i)
}

impl Pattern {
    /// The pattern of two cuts in any one reference (dBi, or dB below the strongest): they are
    /// shifted together so the largest value is 0. No `updown` is the same as `across`.
    pub fn new(across: Vec<f64>, updown: Option<Vec<f64>>) -> Result<Pattern, String> {
        let updown = updown.unwrap_or_else(|| across.clone());
        for cut in [&across, &updown] {
            if !(MIN_SAMPLES..=MAX_SAMPLES).contains(&cut.len()) {
                return Err(format!(
                    "a pattern's cut has {MIN_SAMPLES} to {MAX_SAMPLES} values"
                ));
            }
            if !cut.iter().all(|v| v.is_finite() && v.abs() <= MAX_DB) {
                return Err(format!("a pattern's values are -{MAX_DB} to {MAX_DB} dB"));
            }
        }
        for turn in [0.0, 0.5] {
            if (read(&across, turn) - read(&updown, turn)).abs() > MAX_MISMATCH_DB {
                return Err(format!(
                    "a pattern's cuts both start at the face and pass the back, so they can't differ there by more than {MAX_MISMATCH_DB} dB"
                ));
            }
        }
        let peak = across
            .iter()
            .chain(&updown)
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let down = |cut: Vec<f64>| cut.into_iter().map(|v| v - peak).collect();
        Ok(Pattern {
            across: down(across),
            updown: down(updown),
        })
    }

    /// The gain toward `[face, left, top]` (the direction's parts along the device's axes, any
    /// length), relative to the strongest direction (dB); 0 toward nowhere.
    pub fn gain(&self, [face, left, top]: [f64; 3]) -> f64 {
        let side = left.hypot(top);
        if face.hypot(side) <= 0.0 {
            return 0.0;
        }
        let turn = side.atan2(face) / std::f64::consts::TAU;
        // How much of the sideways part lies along the left–right axis (cos²φ).
        let share = if side > 0.0 {
            (left / side).powi(2)
        } else {
            0.5
        };
        let on = |cut: &[f64], positive: bool| read(cut, if positive { turn } else { -turn });
        share * on(&self.across, left >= 0.0) + (1.0 - share) * on(&self.updown, top >= 0.0)
    }
}

/// A device's pattern in each band (2.4, 5, 6 GHz); `None` where it sends alike all round.
pub type Patterns = [Option<Pattern>; 3];

/// How a router is mounted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mount {
    /// Upright, on a wall or standing on a shelf: the face looks level, the top is up.
    #[default]
    Wall,
    /// Flat on a ceiling: the face looks straight down.
    Ceiling,
}

impl Mount {
    pub const ALL: [Mount; 2] = [Mount::Wall, Mount::Ceiling];

    pub fn id(self) -> &'static str {
        match self {
            Mount::Wall => "wall",
            Mount::Ceiling => "ceiling",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mount::Wall => "Wall or upright",
            Mount::Ceiling => "Ceiling",
        }
    }

    pub fn parse(id: &str) -> Option<Mount> {
        Mount::ALL.into_iter().find(|m| m.id() == id)
    }
}

/// A mounted device's patterns and its axes, in the coordinates the model works in.
#[derive(Clone, Debug, PartialEq)]
pub struct Antenna {
    patterns: Arc<Patterns>,
    face: [f64; 3],
    left: [f64; 3],
    top: [f64; 3],
}

impl Antenna {
    /// `facing` is degrees anticlockwise from the building's +x, seen from above: where the face
    /// looks on a wall, and where the top points on a ceiling. `view` is the view the model
    /// works in ([`Basis::TOP`] for the usual plan).
    pub fn mounted(patterns: Arc<Patterns>, mount: Mount, facing: f64, view: &Basis) -> Antenna {
        let (s, c) = facing.to_radians().sin_cos();
        let level = [c, s, 0.0];
        let (face, top) = match mount {
            Mount::Wall => (level, [0.0, 0.0, 1.0]),
            Mount::Ceiling => ([0.0, 0.0, -1.0], level),
        };
        Antenna {
            patterns,
            face: view.to_view(face),
            left: view.to_view(cross(top, face)),
            top: view.to_view(top),
        }
    }

    /// The gain in `band` along `direction`, relative to the strongest direction (dB).
    pub fn gain(&self, band: Band, direction: [f64; 3]) -> f64 {
        match self.patterns.get(band.index()) {
            Some(Some(p)) => p.gain([self.face, self.left, self.top].map(|a| dot(a, direction))),
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    /// Made up: face 0, left −6, back −20, right −10; top −4, bottom −12.
    fn lopsided() -> Pattern {
        Pattern::new(
            vec![0.0, -6.0, -20.0, -10.0],
            Some(vec![0.0, -4.0, -20.0, -12.0]),
        )
        .unwrap()
    }

    #[test]
    fn each_axis_reads_its_own_sample() {
        let p = lopsided();
        for (d, want) in [
            ([1.0, 0.0, 0.0], 0.0),
            ([0.0, 1.0, 0.0], -6.0),
            ([-1.0, 0.0, 0.0], -20.0),
            ([0.0, -1.0, 0.0], -10.0),
            ([0.0, 0.0, 1.0], -4.0),
            ([0.0, 0.0, -1.0], -12.0),
            // Linear between samples, across the wrap too; length doesn't matter.
            ([5.0, 5.0, 0.0], -3.0),
            ([1.0, -1.0, 0.0], -5.0),
            // Halfway from left to top: half of each cut.
            ([0.0, 1.0, 1.0], -5.0),
            ([0.0, 0.0, 0.0], 0.0),
        ] {
            near(p.gain(d), want);
        }
    }

    #[test]
    fn the_strongest_direction_is_zero_and_the_rest_keep_their_differences() {
        // In dBi, peak 5: the same pattern as in dB below the peak.
        let dbi = Pattern::new(
            vec![5.0, -1.0, -15.0, -5.0],
            Some(vec![5.0, 1.0, -15.0, -7.0]),
        )
        .unwrap();
        assert_eq!(dbi, lopsided());
    }

    #[test]
    fn one_cut_is_the_same_all_round_the_face() {
        let p = Pattern::new(vec![0.0, -8.0, -20.0, -8.0], None).unwrap();
        let want = p.gain([1.0, 0.7, 0.0]);
        for k in 0..36 {
            let (s, c) = (f64::from(k) * 10.0).to_radians().sin_cos();
            near(p.gain([1.0, 0.7 * c, 0.7 * s]), want);
        }
    }

    #[test]
    fn bad_cuts_are_refused() {
        let flat = |n: usize| vec![0.0; n];
        assert!(Pattern::new(flat(4), None).is_ok());
        assert!(Pattern::new(flat(360), Some(flat(5))).is_ok());
        for (across, updown) in [
            (flat(0), None),
            (flat(3), None),
            (flat(361), None),
            (flat(4), Some(flat(0))),
            (vec![0.0, f64::NAN, 0.0, 0.0], None),
            (vec![0.0, f64::INFINITY, 0.0, 0.0], None),
            (vec![0.0, -101.0, 0.0, 0.0], None),
            // The cuts disagree at the face, then at the back.
            (flat(4), Some(vec![-4.0, 0.0, 0.0, 0.0])),
            (flat(4), Some(vec![0.0, 0.0, -4.0, 0.0])),
        ] {
            assert!(
                Pattern::new(across.clone(), updown.clone()).is_err(),
                "{across:?} {updown:?}"
            );
        }
    }

    #[test]
    fn mounts_turn_the_pattern() {
        let patterns: Arc<Patterns> = Arc::new([None, Some(lopsided()), None]);
        let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let minus = |v: [f64; 3]| v.map(|c| -c);
        // On a wall facing +y, the left side is −x.
        let wall = Antenna::mounted(patterns.clone(), Mount::Wall, 90.0, &Basis::TOP);
        near(wall.gain(Band::G5, y), 0.0);
        near(wall.gain(Band::G5, minus(x)), -6.0);
        near(wall.gain(Band::G5, x), -10.0);
        near(wall.gain(Band::G5, minus(y)), -20.0);
        near(wall.gain(Band::G5, z), -4.0);
        // On a ceiling the face is down, the top is where it faces, and the left stays left.
        let ceiling = Antenna::mounted(patterns.clone(), Mount::Ceiling, 90.0, &Basis::TOP);
        near(ceiling.gain(Band::G5, minus(z)), 0.0);
        near(ceiling.gain(Band::G5, z), -20.0);
        near(ceiling.gain(Band::G5, y), -4.0);
        near(ceiling.gain(Band::G5, minus(y)), -12.0);
        near(ceiling.gain(Band::G5, minus(x)), -6.0);
        // A band with no pattern is the same all round.
        near(wall.gain(Band::G2_4, minus(y)), 0.0);
        // Whichever way the building is looked at, a direction in it gets the same gain.
        for id in ["bottom", "front", "back", "left", "right"] {
            let view = Basis::standard(id).unwrap();
            for mount in Mount::ALL {
                let top = Antenna::mounted(patterns.clone(), mount, 30.0, &Basis::TOP);
                let side = Antenna::mounted(patterns.clone(), mount, 30.0, &view);
                for d in [x, y, z, [0.3, -0.8, 0.5]] {
                    near(side.gain(Band::G5, view.to_view(d)), top.gain(Band::G5, d));
                }
            }
        }
    }
}
