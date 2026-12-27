//! 8-to-14 modulation (ECMA-130 clause 19, Annexes D and E), as far as knowing which marks a
//! byte run becomes on a CD.
//!
//! Every byte has one code word, unlike on a DVD (`efm_plus`), but three merging bits go in
//! front of each and those are the drive's: it takes any of up to four patterns that keep the
//! run lengths legal, by a DSV rule of its own. Some pairs of words leave only one legal
//! pattern. A run made of such pairs is "forced": its marks follow from its bytes alone, up to
//! an overall polarity, whatever the drive.

const WORD_BITS: u32 = 14;
pub const MERGE_BITS: u32 = 3;
/// Channel bits a byte takes: its code word and the merging bits in front of it.
pub const SYMBOL_BITS: u32 = MERGE_BITS + WORD_BITS;
const SYNC: u32 = 0b1000_0000_0001_0000_0000_0010;
const SYNC_BITS: u32 = 24;
/// Where the first symbol's code word starts in a frame from `Modulator`. That begins with the
/// merging bits in front of the sync, which the standard counts to the frame before.
pub const FIRST_WORD_BIT: u32 = MERGE_BITS + crate::ecma130::FIRST_SYMBOL_BIT;

/// Annex D, first channel bit in bit 13.
const WORDS: [u16; 256] = [
    0x1220, 0x2100, 0x2420, 0x2220, 0x1100, 0x0110, 0x0420, 0x0900, 0x1240, 0x2040, 0x2440, 0x2240,
    0x1040, 0x0040, 0x0440, 0x0840, 0x2020, 0x2080, 0x2480, 0x0820, 0x1080, 0x0080, 0x0480, 0x0880,
    0x1210, 0x2010, 0x2410, 0x2210, 0x1010, 0x0210, 0x0410, 0x0810, 0x0020, 0x2108, 0x0220, 0x0920,
    0x1108, 0x0108, 0x1020, 0x0908, 0x1248, 0x2048, 0x2448, 0x2248, 0x1048, 0x0048, 0x0448, 0x0848,
    0x0100, 0x2088, 0x2488, 0x2110, 0x1088, 0x0088, 0x0488, 0x0888, 0x1208, 0x2008, 0x2408, 0x2208,
    0x1008, 0x0208, 0x0408, 0x0808, 0x1224, 0x2124, 0x2424, 0x2224, 0x1124, 0x0024, 0x0424, 0x0924,
    0x1244, 0x2044, 0x2444, 0x2244, 0x1044, 0x0044, 0x0444, 0x0844, 0x2024, 0x2084, 0x2484, 0x0824,
    0x1084, 0x0084, 0x0484, 0x0884, 0x1204, 0x2004, 0x2404, 0x2204, 0x1004, 0x0204, 0x0404, 0x0804,
    0x1222, 0x2122, 0x2422, 0x2222, 0x1122, 0x0022, 0x1024, 0x0922, 0x1242, 0x2042, 0x2442, 0x2242,
    0x1042, 0x0042, 0x0442, 0x0842, 0x2022, 0x2082, 0x2482, 0x0822, 0x1082, 0x0082, 0x0482, 0x0882,
    0x1202, 0x0248, 0x2402, 0x2202, 0x1002, 0x0202, 0x0402, 0x0802, 0x1221, 0x2121, 0x2421, 0x2221,
    0x1121, 0x0021, 0x0421, 0x0921, 0x1241, 0x2041, 0x2441, 0x2241, 0x1041, 0x0041, 0x0441, 0x0841,
    0x2021, 0x2081, 0x2481, 0x0821, 0x1081, 0x0081, 0x0481, 0x0881, 0x1201, 0x2090, 0x2401, 0x2201,
    0x1090, 0x0201, 0x0401, 0x0890, 0x0221, 0x2109, 0x1110, 0x0121, 0x1109, 0x0109, 0x1021, 0x0909,
    0x1249, 0x2049, 0x2449, 0x2249, 0x1049, 0x0049, 0x0449, 0x0849, 0x0120, 0x2089, 0x2489, 0x0910,
    0x1089, 0x0089, 0x0489, 0x0889, 0x1209, 0x2009, 0x2409, 0x2209, 0x1009, 0x0209, 0x0409, 0x0809,
    0x1120, 0x2111, 0x2490, 0x0224, 0x1111, 0x0111, 0x0490, 0x0911, 0x0241, 0x2101, 0x0244, 0x0240,
    0x1101, 0x0101, 0x0090, 0x0901, 0x0124, 0x2091, 0x2491, 0x2120, 0x1091, 0x0091, 0x0491, 0x0891,
    0x1211, 0x2011, 0x2411, 0x2211, 0x1011, 0x0211, 0x0411, 0x0811, 0x1102, 0x0102, 0x2112, 0x0902,
    0x1112, 0x0112, 0x1022, 0x0912, 0x2102, 0x2104, 0x0249, 0x0242, 0x1104, 0x0104, 0x0422, 0x0904,
    0x0122, 0x2092, 0x2492, 0x0222, 0x1092, 0x0092, 0x0492, 0x0892, 0x1212, 0x2012, 0x2412, 0x2212,
    0x1012, 0x0212, 0x0412, 0x0812,
];

#[inline]
fn word(byte: u8) -> u16 {
    WORDS[byte as usize]
}

/// ZEROs in front of the first ONE of a code word.
#[inline]
fn leading_zeros(word: u16) -> u32 {
    word.leading_zeros() - (u16::BITS - WORD_BITS)
}

/// The merging patterns that keep 2 to 10 ZEROs between ONEs where `trailing` ZEROs come
/// before them and `leading` after. There is one for any two code words.
fn legal_merges(trailing: u32, leading: u32) -> impl Iterator<Item = u32> {
    let ok = |zeros: u32| (2..=10).contains(&zeros);
    [0b000u32, 0b001, 0b010, 0b100].into_iter().filter(move |&m| match m {
        0 => ok(trailing + 3 + leading),
        _ => {
            let after = m.trailing_zeros();
            ok(trailing + 2 - after) && ok(after + leading)
        }
    })
}

/// Do these two bytes, one after the other, leave the drive one merging pattern only?
pub fn forced(prev: u8, next: u8) -> bool {
    legal_merges(word(prev).trailing_zeros(), leading_zeros(word(next))).count() == 1
}

/// A drive's modulator: bytes go in, the marks it burns come out.
#[derive(Clone, Debug)]
pub struct Modulator {
    /// Every channel bit so far where the level changes.
    pub changes: Vec<u32>,
    /// Channel bits written.
    pub bits: u32,
    /// The level now, 1 or -1, and the sum of all levels so far (DSV).
    level: i32,
    dsv: i32,
    /// ZEROs since the last ONE.
    trailing: u32,
}

impl Default for Modulator {
    fn default() -> Self {
        Self { changes: Vec::new(), bits: 0, level: 1, dsv: 0, trailing: 2 }
    }
}

impl Modulator {
    /// One frame: the sync header, the subcode byte and the 32 symbols. Merging bits are picked
    /// by the rule Annex E prints: the smallest DSV after the word that follows, and a pattern
    /// with a transition where two tie.
    pub fn frame(&mut self, subcode: u8, symbols: &[u8; 32]) {
        self.frame_by(subcode, symbols, |m, word, len, legal| {
            *legal.iter().min_by_key(|&&merge| (m.after(merge << len | word, len + MERGE_BITS).1.abs(), merge == 0)).unwrap()
        });
    }

    /// `frame` for a drive that picks each merging pattern its own way, by `rule`: handed the
    /// modulator, the word to come, its length and the legal patterns.
    fn frame_by(&mut self, subcode: u8, symbols: &[u8; 32], mut rule: impl FnMut(&Self, u32, u32, &[u32]) -> u32) {
        let bytes = std::iter::once(&subcode).chain(symbols).map(|&b| (word(b) as u32, WORD_BITS));
        for (word, len) in std::iter::once((SYNC, SYNC_BITS)).chain(bytes) {
            let leading = word.leading_zeros() - (u32::BITS - len);
            let legal: Vec<u32> = legal_merges(self.trailing, leading).collect();
            let merge = rule(self, word, len, &legal);
            self.push(merge << len | word, len + MERGE_BITS);
        }
    }

    /// (level, DSV) once the low `len` bits of `pattern` are written.
    fn after(&self, pattern: u32, len: u32) -> (i32, i32) {
        (0..len).rev().fold((self.level, self.dsv), |(level, dsv), k| {
            let level = if pattern >> k & 1 == 1 { -level } else { level };
            (level, dsv + level)
        })
    }

    fn push(&mut self, pattern: u32, len: u32) {
        (self.level, self.dsv) = self.after(pattern, len);
        self.changes.extend((0..len).filter(|k| pattern >> (len - 1 - k) & 1 == 1).map(|k| self.bits + k));
        self.bits += len;
        self.trailing = pattern.trailing_zeros();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::rng::SplitMix64;

    /// Frames of `symbols` from a drive that picks merging bits at random.
    pub fn at_random(seed: u64, frames: &[[u8; 32]]) -> Modulator {
        let mut rng = SplitMix64(seed);
        let mut drive = Modulator::default();
        for symbols in frames {
            let subcode = rng.next_u64() as u8;
            drive.frame_by(subcode, symbols, |_, _, _, legal| legal[rng.next_u64() as usize % legal.len()]);
        }
        drive
    }

    fn noise(seed: u64, frames: usize) -> Vec<[u8; 32]> {
        let mut rng = SplitMix64(seed);
        (0..frames).map(|_| [0u8; 32].map(|_| rng.next_u64() as u8)).collect()
    }

    /// The table is typed in, so check what the standard says of it: 256 different words, none
    /// with ONEs closer than 2 or further than 10 ZEROs apart, or too many ZEROs at either end.
    #[test]
    fn every_byte_has_a_legal_word_of_its_own() {
        assert_eq!(WORDS.iter().collect::<std::collections::HashSet<_>>().len(), 256);
        for w in WORDS {
            assert!(w >> WORD_BITS == 0);
            let ones: Vec<u32> = (0..WORD_BITS).filter(|k| w >> k & 1 == 1).collect();
            assert!(ones.windows(2).all(|p| (2..=10).contains(&(p[1] - p[0] - 1))), "{w:014b}");
            assert!(w.trailing_zeros() <= 10 && leading_zeros(w) <= 10, "{w:014b}");
        }
    }

    #[test]
    fn frames_are_588_bits_of_3t_to_11t() {
        let frames = noise(1, 200);
        let mut annex_e = Modulator::default();
        frames.iter().for_each(|f| annex_e.frame(0, f));
        for drive in [&annex_e, &at_random(2, &frames)] {
            assert_eq!(drive.bits, 200 * crate::ecma130::FRAME_BITS);
            assert!(drive.changes.windows(2).all(|p| (3..=11).contains(&(p[1] - p[0]))));
        }
        assert!(annex_e.dsv.abs() < 100, "Annex E's rule keeps the DSV near nothing: {}", annex_e.dsv);
    }

    /// `forced` against the modulator: between forced bytes two drives write the same.
    #[test]
    fn only_forced_pairs_are_the_same_on_every_drive() {
        let gap = |drive: &Modulator, from: u32| -> Vec<u32> {
            let first = from + WORD_BITS;
            drive.changes.iter().filter(|c| (first..first + MERGE_BITS).contains(c)).map(|c| c - first).collect()
        };
        for (prev, next) in noise(3, 40).iter().flat_map(|f| f.windows(2).map(|p| (p[0], p[1])).collect::<Vec<_>>()) {
            let mut symbols = [0u8; 32];
            symbols[..2].copy_from_slice(&[prev, next]);
            let seen: std::collections::HashSet<Vec<u32>> = (0..64).map(|seed| gap(&at_random(seed, &[symbols]), FIRST_WORD_BIT)).collect();
            assert_eq!(seen.len() == 1, forced(prev, next), "{prev:02X} {next:02X}: {seen:?}");
        }
    }
}
