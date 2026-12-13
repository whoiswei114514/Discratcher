//! A library of sync-frame byte runs, each choice free and each putting its diffracted
//! light into one narrow band of spatial frequency.
//!
//! An entry is 91 bytes: a full first-half frame. A second-half frame takes only the
//! first 81, which is why the band is judged on those 81. All bytes are 88 or more and
//! no position lets the drive swap a code word (see `efm`), so the marks are known.
//!
//! The usable band is set by the run lengths: on the choice-free EFM+ graph (`bytes >= 88`,
//! zero drive swap points), Karp's cycle bounds are strictly 2.0 to 5.0 transitions per
//! byte (0.469..1.172 per µm at `bit_um = 0.1333`, with harmonics/split lines reaching
//! 1.25 per µm). Simulated annealing (`build`) covers 0.42..1.12 per µm for the 12-entry
//! calibration swatch; `designer_extend` appends zero-prefix 1–3 byte periodic choice-free
//! cycles whose energy sits almost entirely in discrete lines (purity up to 0.93, DSV <= 7,
//! matching 81B and 91B spectra) with near-zero broadband floor, giving the hologram
//! designer dark off-band options (e.g. `0x83` dark for `g_t >= 0.35`, `0xA7` dark for
//! `|g_t| <= 0.48`) and high-frequency bright lines (`1.17..1.25` per µm) without altering
//! the 12-entry swatch codebook.

use super::efm_plus;
use crate::rng::SplitMix64;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const ENTRY_BYTES: usize = 91;
pub const CORE_BYTES: usize = 81;
pub const F_LOW: f64 = 0.42;
pub const F_HIGH: f64 = 1.12;
/// Half width of the band an entry aims its light into, per µm. About ±0.6° of view.
pub const HALF_BAND: f64 = 0.03;
/// Bounds of the band all energy is compared against.
const EVAL_LO: f64 = 0.15;
const EVAL_HI: f64 = 3.5;
const EVAL_DF: f64 = 0.01;
/// Above this running DSV the run gets penalised: the drive cannot steer it back
/// inside a choice-free frame, and a large one may upset tracking.
pub const DSV_SOFT: i32 = 60;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub bytes: Vec<u8>,
    /// Centre of the band, per µm.
    pub f0: f64,
    /// Share of the 0.15..3.5 per µm energy that lands inside the band.
    pub purity: f64,
    pub dsv_peak: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Codebook {
    pub bit_um: f64,
    pub entries: Vec<Entry>,
}

/// Band powers on the evaluation grid from `eval_lo` up to `EVAL_HI` for a run's marks.
fn band_power_from(trans: &[u32], bit_um: f64, eval_lo: f64) -> Vec<f64> {
    let n = ((EVAL_HI - eval_lo) / EVAL_DF) as usize + 1;
    let mut cur: Vec<(f64, f64)> = trans
        .iter()
        .map(|&x| {
            let a = -std::f64::consts::TAU * eval_lo * x as f64 * bit_um;
            (a.cos(), a.sin())
        })
        .collect();
    let step: Vec<(f64, f64)> = trans
        .iter()
        .map(|&x| {
            let a = -std::f64::consts::TAU * EVAL_DF * x as f64 * bit_um;
            (a.cos(), a.sin())
        })
        .collect();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let f = eval_lo + k as f64 * EVAL_DF;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, c) in cur.iter_mut().enumerate() {
            if i % 2 == 0 {
                re += c.0;
                im += c.1;
            } else {
                re -= c.0;
                im -= c.1;
            }
            let s = step[i];
            *c = (c.0 * s.0 - c.1 * s.1, c.0 * s.1 + c.1 * s.0);
        }
        out.push((re * re + im * im) / (f * f));
    }
    out
}

/// Band powers on the evaluation grid for a run's marks.
fn band_power(trans: &[u32], bit_um: f64) -> Vec<f64> {
    band_power_from(trans, bit_um, EVAL_LO)
}

/// Is the whole run choice free from a SYNC code on?
pub fn choice_free(bytes: &[u8]) -> bool {
    efm_plus::encode_after_sync(bytes).choices.is_empty()
}

struct Scored {
    cost: f64,
    purity: f64,
    dsv_peak: i32,
}

fn score_band(bytes: &[u8], f0: f64, bit_um: f64, half_band: f64) -> Option<Scored> {
    let e = efm_plus::encode_after_sync(bytes);
    if !e.choices.is_empty() {
        return None;
    }
    let core = &e.codes[..CORE_BYTES];
    let p = band_power(&efm_plus::transitions(core), bit_um);
    let total: f64 = p.iter().sum();
    let inside: f64 = p
        .iter()
        .enumerate()
        .filter(|(k, _)| ((EVAL_LO + *k as f64 * EVAL_DF) - f0).abs() <= half_band)
        .map(|(_, v)| v)
        .sum();
    let purity = inside / total.max(1e-12);
    let (_, peak) = efm_plus::dsv(&efm_plus::nrzi(&e.codes));
    let cost = -purity + 0.004 * (peak - DSV_SOFT).max(0) as f64;
    Some(Scored { cost, purity, dsv_peak: peak })
}

fn score(bytes: &[u8], f0: f64, bit_um: f64) -> Option<Scored> {
    score_band(bytes, f0, bit_um, HALF_BAND)
}

/// Random choice-free start, built byte by byte.
fn random_start(rng: &mut SplitMix64) -> Vec<u8> {
    loop {
        let mut v: Vec<u8> = Vec::with_capacity(ENTRY_BYTES);
        let mut stuck = false;
        while v.len() < ENTRY_BYTES {
            let mut placed = false;
            for _ in 0..64 {
                let b = 88 + (rng.next_u64() % 168) as u8;
                v.push(b);
                if choice_free(&v) {
                    placed = true;
                    break;
                }
                v.pop();
            }
            if !placed {
                stuck = true;
                break;
            }
        }
        if !stuck {
            return v;
        }
    }
}

/// Simulated annealing towards one band.
pub fn search(f0: f64, bit_um: f64, iters: usize, seed: u64) -> Entry {
    let mut rng = SplitMix64(seed);
    let mut cur = random_start(&mut rng);
    let mut cs = score(&cur, f0, bit_um).expect("start is choice free");
    let (mut best, mut bs) = (cur.clone(), score(&cur, f0, bit_um).unwrap());
    for it in 0..iters {
        let temp = 0.05 * (1.0 - it as f64 / iters as f64) + 1e-4;
        let mut cand = cur.clone();
        let flips = 1 + (rng.next_u64() % 3) as usize;
        for _ in 0..flips {
            let j = (rng.next_u64() % ENTRY_BYTES as u64) as usize;
            cand[j] = 88 + (rng.next_u64() % 168) as u8;
        }
        let Some(s) = score(&cand, f0, bit_um) else { continue };
        if s.cost < cs.cost || rng.unit() < ((cs.cost - s.cost) / temp).exp() {
            cur = cand;
            cs = s;
            if cs.cost < bs.cost {
                best = cur.clone();
                bs = Scored { cost: cs.cost, purity: cs.purity, dsv_peak: cs.dsv_peak };
            }
        }
    }
    Entry { bytes: best, f0, purity: bs.purity, dsv_peak: bs.dsv_peak }
}

/// Exact fundamental spatial-frequency bounds `(f_lo, f_hi)` (cycles per µm) of infinite
/// choice-free EFM+ runs (`bytes >= 0x58`, zero drive swap choices), computed directly from
/// `efm_plus::main_code` via Karp's minimum/maximum cycle-mean algorithm.
///
/// Every transition flips the NRZI level (half a square-wave cycle), so a cycle with mean
/// `t` transitions per 16-bit codeword has fundamental frequency `t / (32 * bit_um)`.
#[cfg(test)]
pub fn reachable_cycle_band(bit_um: f64) -> (f64, f64) {
    // Vertices are (state in 1..=4, prev_trailing_zeros in 0..=10) -> 44 vertices.
    const N_V: usize = 4 * 11;
    let vid = |s: u8, tz: u32| -> usize { (s as usize - 1) * 11 + (tz.min(10) as usize) };

    let mut adj: Vec<Vec<(usize, i32)>> = vec![Vec::new(); N_V];
    for s in 1..=4u8 {
        for tz in 0..=10u32 {
            let u = vid(s, tz);
            for b in 88..=255u8 {
                if s == 1 || s == 4 {
                    let alt_lz = efm_plus::main_code(b, 5 - s).0.leading_zeros();
                    if (2..=10).contains(&(tz + alt_lz)) {
                        continue;
                    }
                }
                let (code, next_s) = efm_plus::main_code(b, s);
                let next_tz = code.trailing_zeros();
                let v = vid(next_s, next_tz);
                let ones = code.count_ones() as i32;
                adj[u].push((v, ones));
            }
        }
    }

    // Karp's algorithm from vertex (State 1, tz = 0), which is the exact post-SYNC state.
    let start = vid(efm_plus::STATE_AFTER_SYNC, 0);
    let mut dp_min = vec![vec![i32::MAX / 4; N_V]; N_V + 1];
    let mut dp_max = vec![vec![i32::MIN / 4; N_V]; N_V + 1];
    dp_min[0][start] = 0;
    dp_max[0][start] = 0;
    for step in 0..N_V {
        for u in 0..N_V {
            if dp_min[step][u] < i32::MAX / 8 {
                let dmin = dp_min[step][u];
                let dmax = dp_max[step][u];
                for &(v, w) in &adj[u] {
                    if dmin + w < dp_min[step + 1][v] {
                        dp_min[step + 1][v] = dmin + w;
                    }
                    if dmax + w > dp_max[step + 1][v] {
                        dp_max[step + 1][v] = dmax + w;
                    }
                }
            }
        }
    }

    let mut min_mean = f64::INFINITY;
    let mut max_mean = f64::NEG_INFINITY;
    for v in 0..N_V {
        if dp_min[N_V][v] >= i32::MAX / 8 {
            continue;
        }
        let mut worst_min = f64::NEG_INFINITY;
        let mut worst_max = f64::INFINITY;
        for k in 0..N_V {
            if dp_min[k][v] < i32::MAX / 8 {
                let r_min = (dp_min[N_V][v] - dp_min[k][v]) as f64 / (N_V - k) as f64;
                if r_min > worst_min {
                    worst_min = r_min;
                }
                let r_max = (dp_max[N_V][v] - dp_max[k][v]) as f64 / (N_V - k) as f64;
                if r_max < worst_max {
                    worst_max = r_max;
                }
            }
        }
        if worst_min < min_mean {
            min_mean = worst_min;
        }
        if worst_max > max_mean {
            max_mean = worst_max;
        }
    }
    (min_mean / (32.0 * bit_um), max_mean / (32.0 * bit_um))
}

/// Evenly spaced frequencies in `log f` across `[f_lo, f_hi]` (inclusive).
pub fn log_spaced_centres(f_lo: f64, f_hi: f64, n: usize) -> Vec<f64> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![(f_lo * f_hi).sqrt()];
    }
    (0..n).map(|k| f_lo * (f_hi / f_lo).powf(k as f64 / (n - 1) as f64)).collect()
}

/// Exhaustively search all 1 to 3 byte choice-free repeating EFM+ cycles (`bytes >= 0x58`,
/// starting after SYNC in State 1 with `prev_trailing = 0`, returning to State 1 with the
/// first byte still choice-free, `dsv_peak <= dsv_limit`) and return, for each target
/// frequency in `targets`, the highest-purity cycle whose energy lands within
/// `|f - f0| <= half_band` (evaluated on the exact 81-byte core via `score_band`).
#[cfg(test)]
pub fn search_periodic_carriers(
    targets: &[f64],
    bit_um: f64,
    half_band: f64,
    dsv_limit: i32,
) -> Vec<Option<Entry>> {
    #[derive(Clone, Copy)]
    struct Edge {
        b: u8,
        code: u16,
        next_s: u8,
        next_tz: u32,
        alt_lz: u32,
    }
    let mut edges: [Vec<Edge>; 5] = [vec![], vec![], vec![], vec![], vec![]];
    for s in 1..=4u8 {
        for b in 88..=255u8 {
            let (code, next_s) = efm_plus::main_code(b, s);
            let next_tz = code.trailing_zeros();
            let alt_lz = if s == 1 || s == 4 {
                efm_plus::main_code(b, 5 - s).0.leading_zeros()
            } else {
                99
            };
            edges[s as usize].push(Edge { b, code, next_s, next_tz, alt_lz });
        }
    }
    let is_cf = |s: u8, tz: u32, e: &Edge| -> bool {
        if s == 1 || s == 4 {
            !(2..=10).contains(&(tz + e.alt_lz))
        } else {
            true
        }
    };

    // Fast discrete-harmonic purity scorer for a periodic cycle of 1..=3 codewords.
    let eval_cycle = |codes: &[u16], best: &mut [(f64, Vec<u8>)], motif: &[u8]| {
        let total_ones: u32 = codes.iter().map(|c| c.count_ones()).sum();
        let (rep, period_bits) = if total_ones % 2 == 0 {
            (1usize, codes.len() as u32 * 16)
        } else {
            (2usize, codes.len() as u32 * 32)
        };
        let mut d = 0i32;
        let mut peak = 0i32;
        let mut level = false;
        let mut trans = [0u32; 48];
        let mut n_trans = 0usize;
        let mut bit_idx = 0u32;
        for _ in 0..rep {
            for &c in codes {
                for k in (0..16).rev() {
                    if (c >> k) & 1 == 1 {
                        level = !level;
                        trans[n_trans] = bit_idx;
                        n_trans += 1;
                    }
                    d += if level { 1 } else { -1 };
                    peak = peak.max(d.abs());
                    bit_idx += 1;
                }
            }
        }
        if total_ones % 2 == 0 && d != 0 {
            let reps91 = (ENTRY_BYTES / codes.len()) as i32;
            peak = peak.max(d.abs() * reps91);
        }
        if peak > dsv_limit {
            return;
        }
        let len_um = period_bits as f64 * bit_um;
        let f1 = 1.0 / len_um;
        let m_lo = (EVAL_LO / f1).ceil().max(1.0) as u32;
        let m_hi = (EVAL_HI / f1).floor() as u32;
        let mut harms = [(0.0f64, 0.0f64); 64];
        let mut n_h = 0usize;
        let mut total = 0.0f64;
        for m in m_lo..=m_hi {
            let f = m as f64 * f1;
            let (mut re, mut im) = (0.0, 0.0);
            let scale = -std::f64::consts::TAU * (m as f64) / (period_bits as f64);
            for (i, &x) in trans[..n_trans].iter().enumerate() {
                let ang = scale * x as f64;
                let (s, c) = ang.sin_cos();
                if i % 2 == 0 {
                    re += c;
                    im += s;
                } else {
                    re -= c;
                    im -= s;
                }
            }
            let p = (re * re + im * im) / (f * f);
            total += p;
            if n_h < harms.len() {
                harms[n_h] = (f, p);
                n_h += 1;
            }
        }
        if total <= 1e-12 {
            return;
        }
        let inv_total = 1.0 / total;
        for (ti, &f0) in targets.iter().enumerate() {
            let mut inside = 0.0f64;
            for &(f, p) in &harms[..n_h] {
                if (f - f0).abs() <= half_band {
                    inside += p;
                }
            }
            let pur = inside * inv_total;
            if pur > best[ti].0 {
                best[ti].0 = pur;
                best[ti].1.clear();
                best[ti].1.extend_from_slice(motif);
            }
        }
    };

    let init_best = || vec![(0.0f64, Vec::<u8>::new()); targets.len()];
    let mut best = init_best();

    // 1-byte and 2-byte cycles.
    for e0 in &edges[1] {
        if !is_cf(1, 0, e0) {
            continue;
        }
        if e0.next_s == 1 && is_cf(1, e0.next_tz, e0) {
            eval_cycle(&[e0.code], &mut best, &[e0.b]);
        }
        for e1 in &edges[e0.next_s as usize] {
            if !is_cf(e0.next_s, e0.next_tz, e1) {
                continue;
            }
            if e1.next_s == 1 && is_cf(1, e1.next_tz, e0) {
                eval_cycle(&[e0.code, e1.code], &mut best, &[e0.b, e1.b]);
            }
        }
    }

    // 3-byte cycles in parallel.
    let locals: Vec<Vec<(f64, Vec<u8>)>> = edges[1]
        .par_iter()
        .filter(|e0| is_cf(1, 0, e0))
        .map(|e0| {
            let mut local = init_best();
            for e1 in &edges[e0.next_s as usize] {
                if !is_cf(e0.next_s, e0.next_tz, e1) {
                    continue;
                }
                for e2 in &edges[e1.next_s as usize] {
                    if !is_cf(e1.next_s, e1.next_tz, e2)
                        || e2.next_s != 1
                        || !is_cf(1, e2.next_tz, e0)
                    {
                        continue;
                    }
                    eval_cycle(&[e0.code, e1.code, e2.code], &mut local, &[e0.b, e1.b, e2.b]);
                }
            }
            local
        })
        .collect();
    for local in locals {
        for (ti, (pur, motif)) in local.into_iter().enumerate() {
            if pur > best[ti].0 {
                best[ti] = (pur, motif);
            }
        }
    }

    // Convert best motifs to exact 91-byte verified Entries, scored on the 81-byte core.
    targets
        .iter()
        .zip(best)
        .map(|(&f0, (pur, motif))| {
            if pur <= 0.0 || motif.is_empty() {
                return None;
            }
            let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
            let s = score_band(&bytes, f0, bit_um, half_band)?;
            if s.dsv_peak > dsv_limit {
                return None;
            }
            Some(Entry { bytes, f0, purity: s.purity, dsv_peak: s.dsv_peak })
        })
        .collect()
}

/// Band centres spread evenly in log frequency, which is close to even in view angle.
pub fn band_centres(n: usize) -> Vec<f64> {
    log_spaced_centres(F_LOW, F_HIGH, n)
}

pub fn build(n: usize, bit_um: f64, iters: usize, seed: u64) -> Codebook {
    let entries = band_centres(n)
        .into_par_iter()
        .enumerate()
        .map(|(k, f0)| search(f0, bit_um, iters, seed ^ (k as u64).wrapping_mul(0x9E37_79B9)))
        .collect();
    Codebook { bit_um, entries }
}

/// Zero-prefix 1–3 byte periodic choice-free EFM+ cycles spanning the full reachable
/// spatial-frequency band (`0.469..1.250` per µm at `bit_um = 0.1333`), ordered from
/// lowest to highest fundamental frequency.
///
/// Every motif starts directly in SYNC State 1 with `prev_trailing = 0`, returns to
/// `(State 1, trailing_zeros = 0)` at the end of its cycle, uses only bytes `>= 0x58`,
/// offers zero drive swap choices on both 81-byte and 91-byte sync frames, and stays well
/// below `DSV_SOFT` (`dsv_peak <= 7`). Because energy sits in discrete spectral lines
/// rather than broadband noise:
/// - `[0x83]` (`0.469 /µm`, 8T+8T) is dark (`Y <= 0.03`) for `g_t >= 0.35`,
/// - `[0xA7]` (`1.172 /µm`) is dark (`Y <= 0.02`) for `|g_t| <= 0.48` and bright at high `g_t`,
/// - `[0x62, 0x9C, 0x70]` and `[0x65, 0xA5, 0xBC]` (`1.22..1.25 /µm`) rescue far-right views,
/// - intermediate 1–3B cycles cover `0.55..1.09 /µm` with high peak-to-floor contrast.
pub const PERIODIC_MOTIFS: &[&[u8]] = &[
    &[0x83],             // 0.469 /um (2 ones/B)  -- dark-low for g_t >= 0.35
    &[0xC0, 0xCD, 0x6B], // 0.547 /um (7 ones/3B)
    &[0xB2, 0xFF],       // 0.586 /um (5 ones/2B)
    &[0xFF, 0x90, 0x73], // 0.625 /um (8 ones/3B)
    &[0xFD],             // 0.703 /um (3 ones/B, 6T-5T-5T)
    &[0x58, 0x69, 0xB9], // 0.781 /um (10 ones/3B)
    &[0x81, 0xFE],       // 0.820 /um (7 ones/2B)
    &[0x58, 0x64, 0x67], // 0.859 /um (11 ones/3B)
    &[0x6F],             // 0.938 /um (4 ones/B)
    &[0xF2, 0xE4, 0x5B], // 1.016 /um (13 ones/3B)
    &[0x9E, 0xEE],       // 1.055 /um (9 ones/2B)
    &[0xE2, 0xA5, 0xF8], // 1.094 /um (14 ones/3B)
    &[0xA7],             // 1.172 /um (5 ones/B)  -- dark-high for |g_t| <= 0.48 & bright v5..v6
    &[0x62, 0x9C, 0x70], // 1.220 /um (15 ones/3B) -- bright v6..v7
    &[0x65, 0xA5, 0xBC], // 1.250 /um (14 ones/3B) -- bright v7 & dark-high
];

/// Short repeating choice-free EFM+ cycles found by exhaustive search over all 1 to 3 byte
/// cycles on the choice-free graph (bytes >= 0x58, starting after SYNC in State 1 with
/// prev_trailing = 0, returning to State 1 with the first byte still choice-free from the
/// cycle's end trailing zeros, and DSV peak <= 7 to match `PERIODIC_MOTIFS`; 1,456,967
/// cycles searched, plus 18,183,134 high/low-transition 4-byte cycles checked with none
/// beating the top 3-byte winners).
///
/// Scored with `design::responses_seen` (swatch luminance scale, `DEFAULT_SOURCE_BLUR`,
/// `DEFAULT_SIGMA_R`) across the 12h, 1h30, and 3h colour chart placements over both the
/// colour solver's 5-pose robust set and the colour bench's 13-pose tilt/eye/head sweep
/// (`|g_t|` in `[0.00, 0.44]`, visible spatial frequencies `<= 1.10 /um`):
/// - Previous darkest entry `[0xA7]` (dsv 3): robust mean 0.00803 / max 0.04150, sweep mean 0.00869 / max 0.04150
/// - `[0xA5, 0x9E, 0x70]` (dsv 5): robust mean 0.00350 / max 0.01985, sweep mean 0.00317 / max 0.01985
/// - `[0x9E, 0x84, 0x70]` (dsv 4): robust mean 0.00386 / max 0.01981, sweep mean 0.00356 / max 0.01981
/// - `[0x9E, 0x70, 0xA5]` (dsv 3): robust mean 0.00407 / max 0.01972, sweep mean 0.00377 / max 0.01972
///
/// Checked against a live rerun of the search by `dark_motifs_match_exhaustive_efm_search_and_beat_a7`.
pub const DARK_MOTIFS: &[&[u8]] = &[
    &[0xA5, 0x9E, 0x70],
    &[0x9E, 0x84, 0x70],
    &[0x9E, 0x70, 0xA5],
];

fn entry_from_motif(motif: &[u8], bit_um: f64) -> Entry {
    let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
    let e = efm_plus::encode_after_sync(&bytes);
    // Checked in every build: an entry the drive could rewrite would burn something else.
    assert!(e.choices.is_empty(), "periodic motif {motif:02X?} must be choice free");
    let (_, dsv_peak) = efm_plus::dsv(&efm_plus::nrzi(&e.codes));
    let p = band_power(&efm_plus::transitions(&e.codes[..CORE_BYTES]), bit_um);
    let total: f64 = p.iter().sum();
    let (best_k, _) = p
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap_or((0, &0.0));
    let f0 = EVAL_LO + best_k as f64 * EVAL_DF;
    let inside: f64 = p
        .iter()
        .enumerate()
        .filter(|(k, _)| ((EVAL_LO + *k as f64 * EVAL_DF) - f0).abs() <= HALF_BAND)
        .map(|(_, v)| v)
        .sum();
    let purity = inside / total.max(1e-12);
    Entry { bytes, f0, purity, dsv_peak }
}

/// Build the verified 91-byte periodic choice-free entries for `bit_um`.
pub fn periodic_entries(bit_um: f64) -> Vec<Entry> {
    PERIODIC_MOTIFS.iter().map(|motif| entry_from_motif(motif, bit_um)).collect()
}

/// Sub-fundamental 2 to 3 byte periodic choice-free EFM+ cycles (`0.30..0.40 /um` at
/// `bit_um = 0.1333`), found by `search_periodic_carriers` on the log-spaced narrow carrier
/// family across `[0.30, 1.25] /um` (n = 24, 6.4% log step, `HALF_BAND = 0.03`).
///
/// Although Karp's cycle bound on mean transition rate is 2.0 transitions/byte (`0.4689 /um`),
/// asymmetric run-length cycles of 2 to 3 bytes place 40% to 72% of their diffracted power in
/// subharmonic lines down to `0.30 /um` while keeping `dsv_peak <= 7` and zero drive swap
/// choices on both 81-byte and 91-byte sync frames. Adding these 3 motifs to `designer_extend`
/// fills the low-`g_t` red/orange gap at off-12h disc placements (at 1h30 on the 17-pose
/// `+-3 deg` colour bench: design mean dE 0.1482 -> 0.0963, sweep mean dE 0.2246 -> 0.1792,
/// usable tilt @0.15 Oklab 0.4 -> 1.3 deg, white rel Y 0.762 -> 0.937) while leaving 12h
/// design dE and white brightness unchanged.
///
/// Checked against a live rerun of `search_periodic_carriers` by
/// `low_carrier_motifs_match_periodic_search_and_satisfy_constraints`.
pub const LOW_CARRIER_MOTIFS: &[&[u8]] = &[
    &[0x83, 0x91, 0x79], // ~0.312 /um (purity 0.398 at 0.300 /um, dsv 6)
    &[0x9A, 0x79],       // ~0.352 /um (purity 0.544 at 0.340 /um, dsv 6)
    &[0xE6, 0xA1, 0x79], // ~0.391 /um (purity 0.686 at 0.361 /um, dsv 7)
];

/// Build the verified 91-byte sub-fundamental periodic choice-free entries for `bit_um`.
pub fn low_carrier_entries(bit_um: f64) -> Vec<Entry> {
    LOW_CARRIER_MOTIFS.iter().map(|motif| entry_from_motif(motif, bit_um)).collect()
}

/// Below the low carriers, down to `0.15 /um` at `bit_um = 0.1333`: the strongest 1 to 3 byte
/// choice-free cycles `search_periodic_carriers` finds for the low end of the
/// `log_spaced_centres(0.15, 0.29, 6)` grid (index 0) and its middle (index 3). Near the dead
/// diameter, where `|g_t|` is small, only frequencies this low send visible light to the eye,
/// and the codebook has none there.
///
/// They are offered only when a design asks for them (`Scene::dead_zone_carriers`).
pub const DEAD_ZONE_CARRIER_MOTIFS: &[&[u8]] = &[
    &[0x8E, 0x95, 0xF0], // ~0.15 /um (dsv 10)
    &[0x8B, 0x8B, 0x7A], // ~0.22 /um (dsv 5)
];

/// The designer codebook `cb` with the dead-zone carriers after everything it has, so every
/// entry it had keeps its place.
pub fn with_dead_zone_carriers(cb: &Codebook) -> Codebook {
    let mut entries = cb.entries.clone();
    entries.extend(DEAD_ZONE_CARRIER_MOTIFS.iter().map(|motif| entry_from_motif(motif, cb.bit_um)));
    Codebook { bit_um: cb.bit_um, entries }
}

/// Verified ultra-low-frequency choice-free EFM+ cycles (`0.117..0.274 /um` at `bit_um = 0.1333`,
/// `dsv_peak <= 9`, zero drive swap choices on 81B/91B sync frames) that shrink the dead-zone wedge
/// and red-gap near the 3h/9h dead axis when evaluated with `optics::F_MIN_LFC = 0.05`.
pub const ULTRA_LOW_CARRIER_MOTIFS: &[&[u8]] = &[
    &[0x91, 0xF4, 0x90, 0xF0],             // ~0.117 /um (dsv 9, low harmonics)
    &[0x59, 0xD7, 0xF8],                   // ~0.156 /um (dsv 8)
    &[0x92, 0x8F, 0x95, 0xEC],             // ~0.176 /um (dsv 7)
    &[0x8B],                               // ~0.234 /um (dsv 5)
    &[0xF2, 0x83, 0xAB, 0x98, 0xB4, 0x74], // ~0.273 /um (dsv 8)
];

fn entry_from_motif_lfc(motif: &[u8], bit_um: f64) -> Entry {
    const EVAL_LO_LFC: f64 = 0.05;
    let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
    let e = efm_plus::encode_after_sync(&bytes);
    debug_assert!(e.choices.is_empty(), "LFC motif {motif:02X?} must be choice free");
    let (_, dsv_peak) = efm_plus::dsv(&efm_plus::nrzi(&e.codes));
    let p = band_power_from(&efm_plus::transitions(&e.codes[..CORE_BYTES]), bit_um, EVAL_LO_LFC);
    let total: f64 = p.iter().sum();
    let max_bin = (((0.30 - EVAL_LO_LFC) / EVAL_DF).round() as usize).min(p.len().saturating_sub(1));
    let (best_k, _) = p[..=max_bin]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap_or((0, &0.0));
    let f0 = EVAL_LO_LFC + best_k as f64 * EVAL_DF;
    let inside: f64 = p
        .iter()
        .enumerate()
        .filter(|(k, _)| ((EVAL_LO_LFC + *k as f64 * EVAL_DF) - f0).abs() <= HALF_BAND)
        .map(|(_, v)| v)
        .sum();
    let purity = inside / total.max(1e-12);
    Entry { bytes, f0, purity, dsv_peak }
}

/// Build the verified 91-byte ultra-low-frequency choice-free entries (`0.117..0.274 /um`) for `bit_um`.
pub fn ultra_low_carrier_entries(bit_um: f64) -> Vec<Entry> {
    ULTRA_LOW_CARRIER_MOTIFS.iter().map(|motif| entry_from_motif_lfc(motif, bit_um)).collect()
}

/// Build the verified 91-byte dark periodic choice-free entries for `bit_um`.
pub fn dark_entries(bit_um: f64) -> Vec<Entry> {
    DARK_MOTIFS.iter().map(|motif| entry_from_motif(motif, bit_um)).collect()
}

/// Return a designer codebook containing all entries of `base` (unchanged at `0..base.entries.len()`)
/// followed by the high-purity periodic entries, sub-fundamental low-frequency carriers,
/// ultra-low-frequency dead-zone-shrinking carriers, and searched dark entries.
pub fn designer_extend(base: &Codebook) -> Codebook {
    let mut entries = base.entries.clone();
    entries.extend(periodic_entries(base.bit_um));
    entries.extend(low_carrier_entries(base.bit_um));
    entries.extend(ultra_low_carrier_entries(base.bit_um));
    entries.extend(dark_entries(base.bit_um));
    Codebook { bit_um: base.bit_um, entries }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_a_clean_band() {
        let e = search(0.83, 0.1333, 4000, 7);
        assert_eq!(e.bytes.len(), ENTRY_BYTES);
        assert!(e.bytes.iter().all(|&b| b >= 88));
        assert!(choice_free(&e.bytes));
        assert!(e.purity > 0.25, "purity {}", e.purity);
    }

    #[test]
    fn whole_band_is_reachable() {
        let cb = build(6, 0.1333, 20000, 1);
        for e in &cb.entries {
            assert!(e.purity > 0.25, "f0 {} purity {}", e.f0, e.purity);
            assert!(e.dsv_peak < 200, "f0 {} dsv {}", e.f0, e.dsv_peak);
        }
    }

    #[test]
    fn periodic_entries_satisfy_all_efm_and_dsv_constraints() {
        let entries = periodic_entries(0.1333);
        assert_eq!(entries.len(), PERIODIC_MOTIFS.len());
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.bytes.len(), ENTRY_BYTES, "entry {i} length");
            assert!(e.bytes.iter().all(|&b| b >= 0x58), "entry {i} byte below 0x58");
            // Verify both 91-byte (first-half) and 81-byte (second-half) sync frames by encoding.
            let enc91 = efm_plus::encode_after_sync(&e.bytes);
            assert!(enc91.choices.is_empty(), "entry {i} has 91B choices: {:?}", enc91.choices);
            assert!(efm_plus::rll_ok(&enc91.codes), "entry {i} violates 91B RLL");
            let (_, dsv91) = efm_plus::dsv(&efm_plus::nrzi(&enc91.codes));
            assert_eq!(dsv91, e.dsv_peak);
            assert!(dsv91 <= DSV_SOFT, "entry {i} 91B dsv {dsv91} > {DSV_SOFT}");

            let enc81 = efm_plus::encode_after_sync(&e.bytes[..CORE_BYTES]);
            assert!(enc81.choices.is_empty(), "entry {i} has 81B choices: {:?}", enc81.choices);
            assert!(efm_plus::rll_ok(&enc81.codes), "entry {i} violates 81B RLL");
            let (_, dsv81) = efm_plus::dsv(&efm_plus::nrzi(&enc81.codes));
            assert!(dsv81 <= DSV_SOFT, "entry {i} 81B dsv {dsv81} > {DSV_SOFT}");

            assert!(e.purity > 0.45, "entry {i} f0={} purity={}", e.f0, e.purity);
        }
    }

    #[test]
    fn dark_motifs_match_exhaustive_efm_search_and_beat_a7() {
        use super::super::design::{self, DEFAULT_SIGMA_R, DEFAULT_SOURCE_BLUR};
        use super::super::optics;
        use super::super::scene;
        use super::super::turntable::{
            colour_poses, eye_and_lamp, tilted_eye_and_lamp, Options, EYE_HALF_MM, LAMP_MM,
        };
        use crate::preset::reference_preset;

        const DARK_DSV_LIMIT: i32 = 7;

        let preset = reference_preset();
        let bit_um = preset.channel_bit_length_nm * 1e-3;
        let opts = Options::default();

        // Build the 5 robust poses and the 13 bench sweep poses.
        let robust_poses: Vec<([f64; 3], [f64; 3])> =
            colour_poses(&opts, LAMP_MM, 0.0).iter().map(|&(p, _)| p).collect();
        let tilt_degs: [f64; 9] = [-2.0, -1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 2.0];
        let design_pose = eye_and_lamp(&opts, LAMP_MM, 0.0, 0.0);
        let mut sweep_poses = Vec::with_capacity(tilt_degs.len() + 4);
        for &deg in &tilt_degs {
            sweep_poses.push(tilted_eye_and_lamp(&opts, LAMP_MM, deg.to_radians(), 0.0));
        }
        sweep_poses.push(eye_and_lamp(&opts, LAMP_MM, -EYE_HALF_MM, 0.0));
        sweep_poses.push(eye_and_lamp(&opts, LAMP_MM, EYE_HALF_MM, 0.0));
        sweep_poses.push(([0.0, -20.0, opts.distance_mm], design_pose.1));
        sweep_poses.push(([0.0, 20.0, opts.distance_mm], design_pose.1));

        // Sample 5x5 points in each of the 12h, 1h30, and 3h colour chart placements.
        let mut pts = Vec::with_capacity(75);
        for &deg in &[0.0f64, 45.0, 90.0] {
            let a = deg.to_radians();
            let (cx, cy) = (41.0 * a.sin(), -41.0 * a.cos());
            for gy in 0..5 {
                for gx in 0..5 {
                    let x = cx + ((gx as f64 + 0.5) / 5.0 - 0.5) * 20.0;
                    let y = cy + ((gy as f64 + 0.5) / 5.0 - 0.5) * 20.0;
                    pts.push((x, y));
                }
            }
        }
        let gather_g = |poses: &[([f64; 3], [f64; 3])]| -> Vec<(f64, f64)> {
            let mut out = Vec::with_capacity(poses.len() * pts.len());
            for &(eye, lamp) in poses {
                let sc = scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() };
                for &(x, y) in &pts {
                    out.push(scene::g_at(&sc, x, y));
                }
            }
            out
        };
        let g_robust = gather_g(&robust_poses);
        let g_sweep = gather_g(&sweep_poses);

        // Precompute choice-free transitions for bytes 0x58..=0xFF.
        #[derive(Clone, Copy)]
        struct Edge {
            b: u8,
            code: u16,
            next_s: u8,
            next_tz: u32,
            alt_lz: u32,
        }
        let mut edges: [Vec<Edge>; 5] = [vec![], vec![], vec![], vec![], vec![]];
        for s in 1..=4u8 {
            for b in 88..=255u8 {
                let (code, next_s) = efm_plus::main_code(b, s);
                let next_tz = code.trailing_zeros();
                let alt_lz = if s == 1 || s == 4 {
                    efm_plus::main_code(b, 5 - s).0.leading_zeros()
                } else {
                    99
                };
                edges[s as usize].push(Edge { b, code, next_s, next_tz, alt_lz });
            }
        }
        let is_cf = |s: u8, tz: u32, e: &Edge| -> bool {
            if s == 1 || s == 4 {
                !(2..=10).contains(&(tz + e.alt_lz))
            } else {
                true
            }
        };

        // Precompute exact linear luminance weight W(f) averaged over g_sweep.
        let cmf = optics::cmf_table();
        let lams: Vec<f64> = (0..cmf.len())
            .map(|i| (optics::NM_FIRST + i as f64 * optics::NM_STEP) * 1e-3)
            .collect();
        let inv_2s2 = 1.0 / (2.0 * DEFAULT_SIGMA_R * DEFAULT_SIGMA_R);
        const W_BINS: usize = 501;
        const W_DF: f64 = 0.005;
        let mut w_of_f = vec![0.0f64; W_BINS];
        for (il, &lam) in lams.iter().enumerate() {
            let cy = cmf[il][1] * optics::per_solid_angle(lam);
            let sig = optics::blur_at(DEFAULT_SOURCE_BLUR, lam);
            let inv_2sig2 = 1.0 / (2.0 * sig * sig);
            let norm = 1.0 / (sig * std::f64::consts::TAU.sqrt());
            for &(gt, gr) in &g_sweep {
                let fr = gr / lam;
                let env = (-fr * fr * inv_2s2).exp();
                let f0 = gt.abs() / lam;
                let weight = cy * env * norm / g_sweep.len() as f64;
                let lo = ((f0 - 4.0 * sig) / W_DF).floor().max(0.0) as usize;
                let hi = ((f0 + 4.0 * sig) / W_DF).ceil().min((W_BINS - 1) as f64) as usize;
                for bi in lo..=hi {
                    let df = bi as f64 * W_DF - f0;
                    w_of_f[bi] += weight * (-df * df * inv_2sig2).exp();
                }
            }
        }
        let weight_at = |f: f64| -> f64 {
            if f < optics::F_MIN || f >= (W_BINS - 1) as f64 * W_DF {
                return 0.0;
            }
            let x = f / W_DF;
            let k = x as usize;
            let t = x - k as f64;
            w_of_f[k] * (1.0 - t) + w_of_f[k + 1] * t
        };

        let fast_score = |codes: &[u16]| -> Option<f64> {
            let total_ones: u32 = codes.iter().map(|c| c.count_ones()).sum();
            let (rep, period_bits) = if total_ones % 2 == 0 {
                (1usize, codes.len() as u32 * 16)
            } else {
                (2usize, codes.len() as u32 * 32)
            };
            let mut d = 0i32;
            let mut peak = 0i32;
            let mut level = false;
            let mut trans = Vec::with_capacity(total_ones as usize * rep);
            let mut bit_idx = 0u32;
            for _ in 0..rep {
                for &c in codes {
                    for k in (0..16).rev() {
                        if (c >> k) & 1 == 1 {
                            level = !level;
                            trans.push(bit_idx);
                        }
                        d += if level { 1 } else { -1 };
                        peak = peak.max(d.abs());
                        bit_idx += 1;
                    }
                }
            }
            if total_ones % 2 == 0 && d != 0 {
                let reps91 = (ENTRY_BYTES / codes.len()) as i32;
                peak = peak.max(d.abs() * reps91);
            }
            if peak > DARK_DSV_LIMIT {
                return None;
            }
            let len_um = period_bits as f64 * bit_um;
            let f1 = 1.0 / len_um;
            let m_lo = (optics::F_MIN / f1).floor().max(1.0) as u32;
            let m_hi = (1.60 / f1).ceil() as u32;
            let mut y_est = 0.0f64;
            for m in m_lo..=m_hi {
                let f = m as f64 * f1;
                let wf = weight_at(f);
                if wf <= 1e-12 {
                    continue;
                }
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &x) in trans.iter().enumerate() {
                    let ang = -std::f64::consts::TAU * (m as f64) * (x as f64) / (period_bits as f64);
                    let sgn = if i % 2 == 0 { 1.0 } else { -1.0 };
                    re += sgn * ang.cos();
                    im += sgn * ang.sin();
                }
                let p = (re * re + im * im) / (std::f64::consts::TAU * f).powi(2) / (len_um * len_um);
                y_est += wf * p;
            }
            Some(y_est)
        };

        // Exhaustive search over all 1..=3 byte choice-free repeating cycles with DSV <= 7.
        let mut candidates: Vec<(f64, Vec<u8>)> = Vec::new();
        for e0 in &edges[1] {
            if !is_cf(1, 0, e0) || e0.next_s != 1 || !is_cf(1, e0.next_tz, e0) {
                continue;
            }
            if let Some(sc) = fast_score(&[e0.code]) {
                candidates.push((sc, vec![e0.b]));
            }
        }
        for e0 in &edges[1] {
            if !is_cf(1, 0, e0) {
                continue;
            }
            for e1 in &edges[e0.next_s as usize] {
                if !is_cf(e0.next_s, e0.next_tz, e1) || e1.next_s != 1 || !is_cf(1, e1.next_tz, e0) {
                    continue;
                }
                if let Some(sc) = fast_score(&[e0.code, e1.code]) {
                    candidates.push((sc, vec![e0.b, e1.b]));
                }
            }
        }
        let c3: Vec<Vec<(f64, Vec<u8>)>> = edges[1]
            .par_iter()
            .filter(|e0| is_cf(1, 0, e0))
            .map(|e0| {
                let mut local = Vec::new();
                for e1 in &edges[e0.next_s as usize] {
                    if !is_cf(e0.next_s, e0.next_tz, e1) {
                        continue;
                    }
                    for e2 in &edges[e1.next_s as usize] {
                        if !is_cf(e1.next_s, e1.next_tz, e2) || e2.next_s != 1 || !is_cf(1, e2.next_tz, e0) {
                            continue;
                        }
                        if let Some(sc) = fast_score(&[e0.code, e1.code, e2.code]) {
                            if sc < 0.005 {
                                local.push((sc, vec![e0.b, e1.b, e2.b]));
                            }
                        }
                    }
                }
                local
            })
            .collect();
        for local in c3 {
            candidates.extend(local);
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        // Deduplicate by exact 81-byte core codeword sequence and take top 40 + [0xA7] reference.
        let mut unique: Vec<Vec<u8>> = vec![vec![0xA7]];
        let mut seen_codes: std::collections::HashSet<Vec<u16>> = std::collections::HashSet::new();
        {
            let bytes: Vec<u8> = vec![0xA7; ENTRY_BYTES];
            seen_codes.insert(efm_plus::encode_after_sync(&bytes).codes[..CORE_BYTES].to_vec());
        }
        for &(_, ref motif) in &candidates {
            let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
            let enc = efm_plus::encode_after_sync(&bytes);
            if !enc.choices.is_empty() || !efm_plus::rll_ok(&enc.codes) {
                continue;
            }
            let (_, dsv91) = efm_plus::dsv(&efm_plus::nrzi(&enc.codes));
            if dsv91 > DARK_DSV_LIMIT {
                continue;
            }
            if seen_codes.insert(enc.codes[..CORE_BYTES].to_vec()) {
                unique.push(motif.clone());
                if unique.len() >= 41 {
                    break;
                }
            }
        }

        // Exact optics scoring on the 12-entry swatch luminance scale.
        let swatch = design::swatch_codebook(bit_um);
        let mut specs: Vec<optics::Spectrum> =
            swatch.entries.iter().map(|e| design::entry_spectrum(&e.bytes, bit_um)).collect();
        let cand_offset = specs.len();
        for motif in &unique {
            let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
            specs.push(design::entry_spectrum(&bytes, bit_um));
        }
        specs.push(design::plain_spectrum(bit_um));
        let cand_resp = design::responses_seen(
            &specs,
            swatch.entries.len(),
            DEFAULT_SOURCE_BLUR,
            DEFAULT_SIGMA_R,
            &lams,
            &cmf,
        );
        let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
        let eval_c = |idx: usize, gs: &[(f64, f64)]| -> (f64, f64) {
            let mut sum = 0.0;
            let mut mx = 0.0f64;
            for &(gt, gr) in gs {
                let y = luma(cand_resp.at(idx, gt, gr));
                sum += y;
                mx = mx.max(y);
            }
            (sum / gs.len() as f64, mx)
        };

        let (a7_rm, a7_rx) = eval_c(cand_offset, &g_robust);
        let (a7_sm, a7_sx) = eval_c(cand_offset, &g_sweep);

        let mut scored: Vec<(usize, f64, f64, f64, f64)> = (1..unique.len())
            .map(|i| {
                let (rm, rx) = eval_c(cand_offset + i, &g_robust);
                let (sm, sx) = eval_c(cand_offset + i, &g_sweep);
                (i, rm, rx, sm, sx)
            })
            .collect();
        scored.sort_by(|a, b| a.3.total_cmp(&b.3).then_with(|| unique[a.0].cmp(&unique[b.0])));

        // Verify DARK_MOTIFS matches the top 3 winners from our live search and beats [0xA7].
        assert_eq!(DARK_MOTIFS.len(), 3);
        for (rank, &expected) in DARK_MOTIFS.iter().enumerate() {
            let (i, rm, rx, sm, sx) = scored[rank];
            assert_eq!(unique[i].as_slice(), expected, "rank {rank} search winner mismatch");
            assert!(rm < a7_rm * 0.60, "rank {rank} robust mean {rm:.5} must beat 0xA7 {a7_rm:.5}");
            assert!(rx < a7_rx * 0.60, "rank {rank} robust max {rx:.5} must beat 0xA7 {a7_rx:.5}");
            assert!(sm < a7_sm * 0.50, "rank {rank} sweep mean {sm:.5} must beat 0xA7 {a7_sm:.5}");
            assert!(sx < a7_sx * 0.60, "rank {rank} sweep max {sx:.5} must beat 0xA7 {a7_sx:.5}");
        }

        // Verify all dark entries satisfy 81B and 91B choice-free, RLL, and DSV constraints.
        for (i, e) in dark_entries(bit_um).iter().enumerate() {
            assert_eq!(e.bytes.len(), ENTRY_BYTES);
            assert!(e.bytes.iter().all(|&b| b >= 0x58));
            let enc91 = efm_plus::encode_after_sync(&e.bytes);
            assert!(enc91.choices.is_empty(), "dark entry {i} 91B choices");
            assert!(efm_plus::rll_ok(&enc91.codes), "dark entry {i} 91B RLL");
            let (_, dsv91) = efm_plus::dsv(&efm_plus::nrzi(&enc91.codes));
            assert!(dsv91 <= DARK_DSV_LIMIT, "dark entry {i} dsv {dsv91} > {DARK_DSV_LIMIT}");
            let enc81 = efm_plus::encode_after_sync(&e.bytes[..CORE_BYTES]);
            assert!(enc81.choices.is_empty(), "dark entry {i} 81B choices");
            assert!(efm_plus::rll_ok(&enc81.codes), "dark entry {i} 81B RLL");
        }
    }

    #[test]
    fn reachable_cycle_band_matches_efm_bounds() {
        let bit_um = 0.1333;
        let (lo, hi) = reachable_cycle_band(bit_um);
        // 2.0 and 5.0 transitions/byte on the choice-free EFM+ graph.
        assert!((lo - 2.0 / (32.0 * bit_um)).abs() < 1e-9, "lo={lo}");
        assert!((hi - 5.0 / (32.0 * bit_um)).abs() < 1e-9, "hi={hi}");
    }

    #[test]
    fn low_carrier_motifs_match_periodic_search_and_satisfy_constraints() {
        let bit_um = 0.1333;
        // Targets from the 24-point log-spaced grid across [0.30, 1.25] /um where
        // sub-fundamental 2-3B periodic cycles appear (indices 0, 2, 3).
        let grid = log_spaced_centres(0.30, 1.25, 24);
        let targets = [grid[0], grid[2], grid[3]];
        let found = search_periodic_carriers(&targets, bit_um, HALF_BAND, DSV_SOFT);
        let expected = low_carrier_entries(bit_um);
        assert_eq!(found.len(), expected.len());
        for (i, (f_opt, exp)) in found.iter().zip(&expected).enumerate() {
            let f = f_opt.as_ref().expect("periodic carrier found");
            assert_eq!(f.bytes, exp.bytes, "low carrier {i} bytes mismatch");
            assert_eq!(exp.bytes.len(), ENTRY_BYTES);
            assert!(exp.bytes.iter().all(|&b| b >= 0x58));
            let enc91 = efm_plus::encode_after_sync(&exp.bytes);
            assert!(enc91.choices.is_empty(), "low carrier {i} 91B choices");
            assert!(efm_plus::rll_ok(&enc91.codes), "low carrier {i} 91B RLL");
            let (_, dsv91) = efm_plus::dsv(&efm_plus::nrzi(&enc91.codes));
            assert!(dsv91 <= 7, "low carrier {i} dsv {dsv91} > 7");
            let enc81 = efm_plus::encode_after_sync(&exp.bytes[..CORE_BYTES]);
            assert!(enc81.choices.is_empty(), "low carrier {i} 81B choices");
            assert!(efm_plus::rll_ok(&enc81.codes), "low carrier {i} 81B RLL");
            assert!(f.purity > 0.35, "low carrier {i} purity {}", f.purity);
        }
    }

    #[test]
    fn ultra_low_carrier_motifs_are_choice_free_and_cover_low_band() {
        let bit_um = 0.1333;
        let entries = ultra_low_carrier_entries(bit_um);
        assert_eq!(entries.len(), 5);
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.bytes.len(), ENTRY_BYTES);
            assert!(e.bytes.iter().all(|&b| b >= 0x58));
            assert!((0.09..=0.29).contains(&e.f0), "lfc {i} f0={} out of range", e.f0);
            let enc91 = efm_plus::encode_after_sync(&e.bytes);
            assert!(enc91.choices.is_empty(), "lfc {i} 91B choices");
            assert!(efm_plus::rll_ok(&enc91.codes), "lfc {i} 91B RLL");
            let (_, dsv91) = efm_plus::dsv(&efm_plus::nrzi(&enc91.codes));
            assert!(dsv91 <= 10, "lfc {i} dsv {dsv91} > 10");
            let enc81 = efm_plus::encode_after_sync(&e.bytes[..CORE_BYTES]);
            assert!(enc81.choices.is_empty(), "lfc {i} 81B choices");
            assert!(efm_plus::rll_ok(&enc81.codes), "lfc {i} 81B RLL");
        }
    }
}

#[cfg(test)]
mod dead_zone_tests {
    use super::*;

    #[test]
    fn dead_zone_carrier_motifs_match_periodic_search() {
        let bit_um = 0.1333;
        let grid = log_spaced_centres(0.15, 0.29, 6);
        let found = search_periodic_carriers(&[grid[0], grid[3]], bit_um, HALF_BAND, DSV_SOFT);
        for (motif, hit) in DEAD_ZONE_CARRIER_MOTIFS.iter().zip(found) {
            let hit = hit.expect("the search finds a carrier");
            let bytes: Vec<u8> = (0..ENTRY_BYTES).map(|i| motif[i % motif.len()]).collect();
            assert_eq!(hit.bytes, bytes, "motif {motif:02X?}");
            assert!(choice_free(&bytes) && hit.dsv_peak <= DSV_SOFT);
        }
        let base = Codebook { bit_um, entries: periodic_entries(bit_um) };
        let extended = with_dead_zone_carriers(&base);
        assert_eq!(&extended.entries[..base.entries.len()], &base.entries[..], "earlier entries keep their place");
        assert_eq!(extended.entries.len(), base.entries.len() + DEAD_ZONE_CARRIER_MOTIFS.len());
    }
}
