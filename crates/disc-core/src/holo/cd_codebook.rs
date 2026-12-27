//! The designer's codebook on a CD.
//!
//! A frame is 588 channel bits, 0.16 mm of track. Of its 32 symbols a host fills 24, in two
//! runs of 12 with Q parity between them and P parity after, so a run is what an entry is
//! written into. CIRC takes the symbols of one run from sectors up to 108 frames back, where
//! some places hold headers and EDC, not user bytes: in the end a host has 63 % of the
//! symbols, and about half of the runs miss a few of theirs.
//!
//! That share is too large, and too finely mixed in, to add as an even haze the way a DVD's is
//! (`Media::drive_share`). Each option is instead what a drive would burn if the whole track
//! were given to it, everything the drive adds included (`recorded`).
//!
//! A channel bit is twice as long as a DVD's, so no run repeats faster than 0.60 per µm and
//! nothing a CD burns keeps all its light out of sight. Green and blue come from the overtones
//! and in-between lines of uneven runs, and dark from runs whose lines fall either side of
//! what an eye gets at that place.

use super::codebook::{self, Codebook};
use super::efm::{self, Modulator, FIRST_WORD_BIT, MERGE_BITS, SYMBOL_BITS};
use super::optics::{self, Spectrum};
use crate::carver::track_threshold;
use crate::ecma130::{self, DARK_BYTE, FRAMES_PER_SECTOR, FRAME_BITS, LIGHT_BYTE, MODE1_USER_OFFSET, RAW_BYTES, SECTOR_BYTES};
use crate::media::Media;
use crate::rng::SplitMix64;

/// Symbols in a run, and how many runs a frame has.
pub const RUN_SYMBOLS: usize = 12;
pub const RUNS_PER_FRAME: usize = 2;
/// Slots from one run's first symbol to the next one's: the run, then four of parity.
const RUN_STRIDE: usize = RUN_SYMBOLS + 4;
/// Channel bits from a run's first code word to the end of its last.
const RUN_BITS: u32 = RUN_SYMBOLS as u32 * SYMBOL_BITS - MERGE_BITS;

/// Which run of its frame a data slot is in, and its place there.
#[inline]
pub fn run_place(slot: u8) -> (usize, usize) {
    (slot as usize / RUN_STRIDE, slot as usize % RUN_STRIDE)
}

/// Middle of a run on the track, in channel bits.
#[inline]
pub fn run_centre(frame: u64, run: usize) -> f64 {
    let first = (run * RUN_STRIDE) as u8;
    0.5 * (ecma130::symbol_bit(frame as f64, first) + ecma130::symbol_bit(frame as f64, first + RUN_SYMBOLS as u8 - 1))
}

/// `motif` over a whole run.
fn fill(motif: &[u8]) -> Vec<u8> {
    motif.iter().copied().cycle().take(RUN_SYMBOLS).collect()
}

/// Sectors simulated for one spectrum, enough to even out what the drive adds.
const SIMULATED_SECTORS: usize = 2;

/// The marks of a track whose user bytes are `user(frame, slot, place in the raw sector)`, frame
/// by frame. Parity, headers and subcode are as good as random, and the same for every call.
fn recorded_frames(sectors: usize, user: impl Fn(u64, u8, usize) -> u8) -> Vec<Vec<u32>> {
    let per_sector = FRAMES_PER_SECTOR as usize;
    let placements = ecma130::placements();
    let mut rng = SplitMix64(0xCD);
    let mut drive = Modulator::default();
    (0..sectors * per_sector)
        .map(|frame| {
            let mut symbols = [0u8; 32].map(|_| rng.next_u64() as u8);
            for (q, at) in placements.iter().enumerate() {
                // Counted from two sectors on, as the longest delay is more than one.
                let sent = (frame + 2 * per_sector - at.delay as usize) % per_sector;
                let raw = (sent * (RAW_BYTES / per_sector) + q) ^ 1;
                if (MODE1_USER_OFFSET..MODE1_USER_OFFSET + SECTOR_BYTES).contains(&raw) {
                    symbols[at.slot as usize] = user(frame as u64, at.slot, raw);
                }
            }
            drive.changes.clear();
            let start = drive.bits;
            drive.frame(rng.next_u64() as u8, &symbols);
            drive.changes.iter().map(|c| c - start).collect()
        })
        .collect()
}

fn recorded(bit_um: f64, user: impl Fn(u64, u8, usize) -> u8) -> Spectrum {
    let frames = recorded_frames(SIMULATED_SECTORS, user);
    let mut sum = Spectrum { df: optics::F_MAX / optics::BINS as f64, s: vec![0.0; optics::BINS + 1] };
    for changes in &frames {
        let one = optics::spectrum(changes, FRAME_BITS, bit_um, 0.0);
        sum.s.iter_mut().zip(one.s).for_each(|(a, b)| *a += b / frames.len() as f32);
    }
    sum
}

/// A track given to one entry.
pub fn entry_spectrum(bytes: &[u8], bit_um: f64) -> Spectrum {
    recorded(bit_um, |_, slot, _| bytes[run_place(slot).1])
}

/// A track of zeros from the host, which the drive scrambles.
pub fn plain_spectrum(bit_um: f64) -> Spectrum {
    let scrambled = ecma130::scramble_table();
    recorded(bit_um, |_, _, raw| scrambled[raw])
}

/// A track carved as the carve page does, for the light fraction `p`.
pub fn carve_spectrum(p: f64, bit_um: f64) -> Spectrum {
    recorded(bit_um, |frame, slot, _| if (track_threshold(frame, slot) as f64) < p { LIGHT_BYTE } else { DARK_BYTE })
}

/// Where along `|g_t|` white is measured: the middle of the ring, a quarter turn from the usual
/// lamp (`turntable::LAMP_MM`).
pub const WHITE_GT: f64 = 0.35;

/// The highest running DSV a motif may reach within a run. A drive cannot steer it there, and
/// tracking suffers from a large one.
pub const MOTIF_DSV_LIMIT: i32 = 15;

/// Repeating runs of 1 to 3 bytes with no merging bits for the drive to choose, most useful
/// first. Of all such cycles within `MOTIF_DSV_LIMIT`, each is the one that adds most to the
/// colours a mix can reach, over `|g_t|` from 0.06 to 0.50.
///
/// Checked against a live rerun of the search by `motifs_match_the_search`.
#[rustfmt::skip]
pub const MOTIFS: &[&[u8]] = &[
    &[0xAA, 0xF8], &[0x91], &[0x92, 0xBA, 0xA9], &[0xAA, 0xB2], &[0x7C, 0x89],
    &[0x83, 0xC4], &[0x88, 0xF1, 0xBA], &[0x8C], &[0x7A, 0x8A], &[0x74, 0xA1, 0x82],
    &[0xA9, 0xF2], &[0xA8], &[0x74, 0x83, 0x94], &[0x7C, 0xA9, 0x9A], &[0x8C, 0xF8, 0xB9],
    &[0x61, 0xAA, 0xC4], &[0x01, 0x9A, 0x82], &[0x82, 0xBA, 0x9A], &[0x88, 0xBA, 0xB1], &[0x83, 0xFB, 0x83],
    &[0xA9, 0xF4, 0xE2], &[0xAB, 0xB8, 0xB8], &[0xA8, 0xAB], &[0xA9, 0xBA, 0xF2], &[0xC1, 0xD9, 0xD9],
    &[0x74, 0xC1, 0xDB], &[0x92, 0x92, 0xBA],
];

/// The marks `bytes` make as a run, in channel bits from its first code word, and the highest
/// DSV on the way, starting from none.
fn run_marks(bytes: &[u8]) -> (Vec<u32>, i32) {
    let mut symbols = [0u8; 32];
    symbols[..RUN_SYMBOLS].copy_from_slice(bytes);
    let mut drive = Modulator::default();
    drive.frame(0, &symbols);
    let run = FIRST_WORD_BIT..FIRST_WORD_BIT + RUN_BITS;
    let changes: Vec<u32> = drive.changes.iter().filter(|c| run.contains(c)).map(|c| c - run.start).collect();
    let (mut level, mut dsv, mut peak, mut from) = (1i32, 0i32, 0i32, 0u32);
    for &to in changes.iter().chain([&(run.end - run.start)]) {
        dsv += level * (to - from) as i32;
        peak = peak.max(dsv.abs());
        (level, from) = (-level, to);
    }
    (changes, peak)
}

pub fn codebook(bit_um: f64) -> Codebook {
    let entries = MOTIFS.iter().map(|motif| {
        let bytes = fill(motif);
        // Checked in every build: an entry the drive could rewrite would burn something else.
        assert!(bytes.windows(2).all(|p| efm::forced(p[0], p[1])), "motif {motif:02X?} leaves merging bits to the drive");
        let (changes, dsv_peak) = run_marks(&bytes);
        codebook::describe(bytes, &changes, dsv_peak, bit_um)
    });
    Codebook { media: Media::Cd, bit_um, entries: entries.collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    const BIT_UM: f64 = ecma130::NOMINAL_BIT_LENGTH_NM * 1e-3;

    fn luma(c: [f64; 3]) -> f64 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    /// Every cycle of 1 to 3 bytes whose joins are all forced, once, not once per rotation.
    fn forced_cycles() -> Vec<Vec<u8>> {
        let next: Vec<Vec<u8>> = (0..=255).map(|a| (0..=255).filter(|&b| efm::forced(a, b)).collect()).collect();
        let mut out = Vec::new();
        for a in 0..=255u8 {
            if efm::forced(a, a) {
                out.push(vec![a]);
            }
            for &b in next[a as usize].iter().filter(|&&b| b >= a) {
                if b > a && efm::forced(b, a) {
                    out.push(vec![a, b]);
                }
                out.extend(next[b as usize].iter().filter(|&&c| c >= a && (b, c) != (a, a) && efm::forced(c, a)).map(|&c| vec![a, b, c]));
            }
        }
        out
    }

    /// How a track of `motif` looks at each of `gts`, coarser than `design::responses_seen` so
    /// that every cycle can be tried.
    fn look(motif: &[u8], gts: &[f64]) -> Vec<[f64; 3]> {
        const DF: f64 = 0.02;
        const BINS: usize = 85;
        let bytes = fill(motif);
        let frames = recorded_frames(1, |_, slot, _| bytes[run_place(slot).1]);
        let mut sum = Spectrum { df: DF, s: vec![0.0; BINS + 1] };
        for changes in frames.iter().step_by(3) {
            let one = optics::spectrum_on(DF, BINS, changes, FRAME_BITS, BIT_UM, 0.0);
            sum.s.iter_mut().zip(one.s).for_each(|(a, b)| *a += b);
        }
        let seen = sum.blurred(super::super::design::DEFAULT_SOURCE_BLUR);
        let cmf = optics::cmf_table();
        let white = optics::white_of(&cmf);
        gts.iter()
            .map(|gt| {
                let mut xyz = [0.0; 3];
                for (i, c) in cmf.iter().enumerate() {
                    let lam = (optics::NM_FIRST + i as f64 * optics::NM_STEP) * 1e-3;
                    let p = seen.at(gt / lam) as f64 * optics::per_solid_angle(lam);
                    (0..3).for_each(|k| xyz[k] += p * c[k]);
                }
                optics::seen_rgb(xyz, white)
            })
            .collect()
    }

    /// What each option adds to the colours a mix can reach. A mix reaches the convex hull of
    /// its options' looks, so an option is worth how far it pushes the hull out: for each
    /// `|g_t|`, towards white, three primaries, three secondaries and black, each as a share of
    /// the best any cycle does.
    struct Reach {
        cycles: Vec<Vec<u8>>,
        shares: Vec<[f64; Self::WAYS]>,
    }

    impl Reach {
        const GTS: usize = 23;
        const HUES: [[f64; 3]; 6] = [[1.0, -0.5, -0.5], [-0.5, 1.0, -0.5], [-0.5, -0.5, 1.0], [0.5, 0.5, -1.0], [-1.0, 0.5, 0.5], [0.5, -1.0, 0.5]];
        const WAYS: usize = Self::GTS * (Self::HUES.len() + 2);

        fn of(cycles: Vec<Vec<u8>>) -> Self {
            let gts: [f64; Self::GTS] = std::array::from_fn(|i| 0.06 + i as f64 * 0.02);
            let mut shares: Vec<[f64; Self::WAYS]> = cycles
                .par_iter()
                .map(|m| {
                    let mut out = [0.0; Self::WAYS];
                    for (ways, c) in out.chunks_exact_mut(Self::HUES.len() + 2).zip(look(m, &gts)) {
                        ways[0] = luma(c);
                        ways[1] = 1.0 / luma(c);
                        ways[2..].iter_mut().zip(Self::HUES).for_each(|(w, h)| *w = (h[0] * c[0] + h[1] * c[1] + h[2] * c[2]).max(0.0));
                    }
                    out
                })
                .collect();
            for w in 0..Self::WAYS {
                let best = shares.iter().map(|s| s[w]).fold(f64::MIN_POSITIVE, f64::max);
                shares.iter_mut().for_each(|s| s[w] /= best);
            }
            Self { cycles, shares }
        }

        /// What `shares` adds to `have`. Everything is seen against the dark, so that counts twice.
        fn gain(shares: &[f64; Self::WAYS], have: &[f64; Self::WAYS]) -> f64 {
            let weight = |w: usize| if w % (Self::HUES.len() + 2) == 1 { 2.0 } else { 1.0 };
            (0..Self::WAYS).map(|w| weight(w) * (shares[w] - have[w]).max(0.0)).sum()
        }

        fn add(shares: &[f64; Self::WAYS], have: &mut [f64; Self::WAYS]) {
            have.iter_mut().zip(shares).for_each(|(h, s)| *h = h.max(*s));
        }

        /// The `n` best cycles, each the one that adds most to those before it, and all they reach.
        fn search(&self, n: usize) -> (Vec<&[u8]>, f64) {
            let mut have = [0.0; Self::WAYS];
            let picks = (0..n).map(|_| {
                let gains: Vec<f64> = self.shares.par_iter().map(|s| Self::gain(s, &have)).collect();
                let at = (0..gains.len()).max_by(|&a, &b| gains[a].total_cmp(&gains[b])).unwrap();
                Self::add(&self.shares[at], &mut have);
                &self.cycles[at][..]
            });
            let picks = picks.collect();
            (picks, Self::gain(&have, &[0.0; Self::WAYS]))
        }

        /// All that `motifs` reach.
        fn total(&self, motifs: &[&[u8]]) -> f64 {
            let mut have = [0.0; Self::WAYS];
            for m in motifs {
                let at = self.cycles.iter().position(|c| c == m).unwrap_or_else(|| panic!("{m:02X?} is not a forced cycle within the DSV limit"));
                Self::add(&self.shares[at], &mut have);
            }
            Self::gain(&have, &[0.0; Self::WAYS])
        }
    }

    /// What the whole design rests on: a run's marks are its entry's on any drive, whatever comes
    /// before and after it.
    #[test]
    fn every_drive_burns_an_entry_the_same() {
        let gaps = |changes: &[u32]| changes.windows(2).map(|p| p[1] - p[0]).collect::<Vec<_>>();
        for (i, entry) in codebook(BIT_UM).entries.iter().enumerate() {
            let (want, dsv) = run_marks(&entry.bytes);
            assert!(dsv <= MOTIF_DSV_LIMIT);
            assert!(!gaps(&want).windows(2).any(|p| p == [11, 11]), "{:02X?} looks like a sync", entry.bytes);
            for seed in 0..20 {
                let mut rng = SplitMix64(1000 * i as u64 + seed);
                let mut symbols = [0u8; 32].map(|_| rng.next_u64() as u8);
                for run in 0..RUNS_PER_FRAME {
                    symbols[run * RUN_STRIDE..][..RUN_SYMBOLS].copy_from_slice(&entry.bytes);
                }
                let drive = efm::tests::at_random(seed, &[symbols]);
                for run in 0..RUNS_PER_FRAME {
                    let first = FIRST_WORD_BIT + (run * RUN_STRIDE) as u32 * SYMBOL_BITS;
                    let got: Vec<u32> = drive.changes.iter().filter(|c| (first..first + RUN_BITS).contains(c)).map(|c| c - first).collect();
                    assert_eq!(got, want, "{:02X?}, run {run}", entry.bytes);
                }
            }
        }
    }

    /// Runs and data slots are the same symbols, and a run's middle is where its symbols are.
    #[test]
    fn runs_cover_the_data_slots() {
        let mut places: Vec<(usize, usize)> = ecma130::placements().iter().map(|p| run_place(p.slot)).collect();
        places.sort();
        assert_eq!(places, (0..RUNS_PER_FRAME).flat_map(|r| (0..RUN_SYMBOLS).map(move |p| (r, p))).collect::<Vec<_>>());
        for run in 0..RUNS_PER_FRAME {
            let slots = ecma130::placements().map(|p| p.slot).into_iter().filter(|s| run_place(*s).0 == run);
            let mean = slots.map(|s| ecma130::symbol_bit(7.0, s)).sum::<f64>() / RUN_SYMBOLS as f64;
            assert!((run_centre(7, run) - mean).abs() < 1e-6);
        }
    }

    /// Compared by what they reach, as near ties fall either way with the platform's sines.
    #[test]
    fn motifs_match_the_search() {
        let cycles = forced_cycles().into_par_iter().filter(|m| run_marks(&fill(m)).1 <= MOTIF_DSV_LIMIT).collect();
        let reach = Reach::of(cycles);
        let (found, best) = reach.search(MOTIFS.len());
        let ours = reach.total(MOTIFS);
        assert!(ours > 0.999 * best, "{ours} of {best}; found {found:02X?}");
        let all = Reach::gain(&[1.0; Reach::WAYS], &[0.0; Reach::WAYS]);
        assert!(best > 0.93 * all, "{MOTIFS:?} reach {best} of {all}");
    }
}
