//! Quran metadata: surah, juz, and page boundaries, ayah ranges, memorisation
//! order, and coverage. Pure functions over embedded data, no database.
//!
//! Data: Tanzil Quran Metadata 1.0 (tanzil.net), CC BY 3.0.

use std::sync::OnceLock;

const AYAT: usize = 6236;
const WORDS: usize = AYAT.div_ceil(64);

pub struct Surah {
    pub number: u8,
    pub name: &'static str,
    pub ayat: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct Ayah {
    pub surah: u8,
    pub ayah: u16,
}

struct Data {
    surahs: Vec<Surah>,
    /// Global index of the first ayah of each surah.
    surah_starts: Vec<u16>,
    /// Global index of the first ayah of each juz.
    juz_starts: Vec<u16>,
    /// Global index of the first ayah of each page.
    page_starts: Vec<u16>,
}

/// Data lines of an embedded TSV file.
fn rows(tsv: &'static str) -> impl Iterator<Item = [&'static str; 3]> {
    tsv.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.split('\t');
            std::array::from_fn(|_| columns.next().expect("quran data: missing column"))
        })
}

fn num<T: std::str::FromStr>(text: &str) -> T {
    text.parse()
        .ok()
        .expect("quran data: column is not a number")
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let surahs: Vec<Surah> = rows(include_str!("surah.tsv"))
            .map(|[number, ayat, name]| Surah {
                number: num(number),
                name,
                ayat: num(ayat),
            })
            .collect();
        let surah_starts: Vec<u16> = surahs
            .iter()
            .scan(0, |next, s| {
                let start = *next;
                *next += s.ayat;
                Some(start)
            })
            .collect();
        let starts = |tsv| -> Vec<u16> {
            rows(tsv)
                .map(|[_, surah, ayah]| {
                    surah_starts[num::<usize>(surah) - 1] + num::<u16>(ayah) - 1
                })
                .collect()
        };
        let juz_starts = starts(include_str!("juz.tsv"));
        let page_starts = starts(include_str!("halaman.tsv"));
        Data {
            surahs,
            surah_starts,
            juz_starts,
            page_starts,
        }
    })
}

/// All 114 surah in mushaf order.
pub fn surahs() -> &'static [Surah] {
    &data().surahs
}

pub fn surah(number: u8) -> Option<&'static Surah> {
    surahs().get(usize::from(number).checked_sub(1)?)
}

/// Global ayah number (0–6235) in mushaf order.
pub fn index(at: Ayah) -> Option<u16> {
    let s = surah(at.surah)?;
    (1..=s.ayat)
        .contains(&at.ayah)
        .then(|| data().surah_starts[usize::from(at.surah) - 1] + at.ayah - 1)
}

pub fn at(index: u16) -> Option<Ayah> {
    if usize::from(index) >= AYAT {
        return None;
    }
    let starts = &data().surah_starts;
    let surah = starts.partition_point(|&start| start <= index);
    Some(Ayah {
        surah: surah as u8,
        ayah: index - starts[surah - 1] + 1,
    })
}

/// 1-based number of the section holding `at`; 0 if `at` does not exist.
fn section_of(starts: &[u16], at: Ayah) -> usize {
    index(at).map_or(0, |i| starts.partition_point(|&start| start <= i))
}

/// Juz (1–30) holding `at`; 0 if `at` does not exist.
pub fn juz_of(at: Ayah) -> u8 {
    section_of(&data().juz_starts, at) as u8
}

/// Mushaf page (1–604) holding `at`; 0 if `at` does not exist.
pub fn page_of(at: Ayah) -> u16 {
    section_of(&data().page_starts, at) as u16
}

/// Order in which a pondok has santri memorise the surah.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    /// 1, 2, …, 114.
    Maju,
    /// 1, 114, 113, …, 78, then 2, 3, …, 77.
    Juz30,
}

impl Order {
    pub fn as_str(self) -> &'static str {
        match self {
            Order::Maju => "maju",
            Order::Juz30 => "juz30",
        }
    }

    pub fn parse(text: &str) -> Option<Order> {
        [Order::Maju, Order::Juz30]
            .into_iter()
            .find(|order| order.as_str() == text)
    }

    pub fn label(self) -> &'static str {
        match self {
            Order::Maju => "Maju (Al-Fatihah sampai An-Nas)",
            Order::Juz30 => "Juz 30 dulu (An-Nas sampai An-Naba', lalu Al-Baqarah)",
        }
    }

    /// Where the surah comes in the order; higher is later.
    fn position(self, surah: u8) -> u8 {
        match (self, surah) {
            (Order::Juz30, 1) => 0,
            (Order::Juz30, 78..) => 115u8.saturating_sub(surah),
            (Order::Juz30, _) => surah + 36,
            (Order::Maju, _) => surah,
        }
    }

    fn next_surah(self, surah: u8) -> Option<u8> {
        match (self, surah) {
            (Order::Maju, 114) | (Order::Juz30, 77) => None,
            (Order::Juz30, 1) => Some(114),
            (Order::Juz30, 78) => Some(2),
            (Order::Juz30, 79..) => Some(surah - 1),
            _ => Some(surah + 1),
        }
    }
}

/// Where a santri without any setoran starts.
pub fn first(_order: Order) -> Ayah {
    Ayah { surah: 1, ayah: 1 }
}

/// The ayah to memorise after `end`; `None` once the order is finished
/// (or if `end` does not exist).
pub fn next_after(order: Order, end: Ayah) -> Option<Ayah> {
    index(end)?;
    if end.ayah < surah(end.surah)?.ayat {
        Some(Ayah {
            ayah: end.ayah + 1,
            ..end
        })
    } else {
        order
            .next_surah(end.surah)
            .map(|surah| Ayah { surah, ayah: 1 })
    }
}

/// The ayah to memorise after a whole range: what follows the last covered ayah
/// of the surah that comes latest in the order, which in `juz30` need not be the
/// range's end. `None` once the order is finished.
pub fn next_after_range(order: Order, range: &Range) -> Option<Ayah> {
    let (start, end) = (range.start, range.end);
    let latest = (start.surah..=end.surah).max_by_key(|&number| order.position(number))?;
    let ayah = if latest == end.surah {
        end.ayah
    } else {
        surah(latest)?.ayat
    };
    next_after(
        order,
        Ayah {
            surah: latest,
            ayah,
        },
    )
}

/// A valid, non-empty run of ayat in mushaf order; build it with [`range`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Range {
    pub start: Ayah,
    pub end: Ayah,
}

fn checked_index(at: Ayah) -> Result<u16, String> {
    let s = surah(at.surah).ok_or("Surah tidak dikenal")?;
    if at.ayah == 0 {
        return Err("Ayat harus 1 atau lebih".to_string());
    }
    index(at).ok_or_else(|| format!("Surah {} hanya {} ayat", s.name, s.ayat))
}

/// Checks both ends and their order; the error is a message for the user.
pub fn range(start: Ayah, end: Ayah) -> Result<Range, String> {
    if checked_index(start)? > checked_index(end)? {
        // Across surah the user most likely wrote them in the order recited.
        return Err(match (surah(start.surah), surah(end.surah)) {
            (Some(later), Some(earlier)) if later.number != earlier.number => format!(
                "Tulis menurut urutan mushaf: Surah awal {}, Surah akhir {}",
                earlier.name, later.name
            ),
            _ => "Ayat akhir harus sama dengan atau setelah ayat awal".to_string(),
        });
    }
    Ok(Range { start, end })
}

impl Range {
    /// Global indexes of both ends. The fields are public, so a hand-built
    /// `Range` could be invalid; that is a programming error.
    fn bounds(&self) -> (u16, u16) {
        match (index(self.start), index(self.end)) {
            (Some(start), Some(end)) if start <= end => (start, end),
            _ => panic!("invalid Quran range"),
        }
    }

    /// `Yasin 1–12`, or `Al-Mulk 25 – Al-Qalam 3` across surah.
    pub fn label(&self) -> String {
        let name = |number| surah(number).map_or("", |s| s.name);
        let (start, end) = (self.start, self.end);
        if start.surah == end.surah {
            format!("{} {}–{}", name(start.surah), start.ayah, end.ayah)
        } else {
            format!(
                "{} {} – {} {}",
                name(start.surah),
                start.ayah,
                name(end.surah),
                end.ayah
            )
        }
    }

    pub fn ayat_count(&self) -> u16 {
        let (start, end) = self.bounds();
        end - start + 1
    }
}

/// The set of memorised ayat; an ayah added twice counts once.
pub struct Coverage {
    bits: [u64; WORDS],
}

impl Default for Coverage {
    fn default() -> Self {
        Self::new()
    }
}

impl Coverage {
    pub fn new() -> Self {
        Coverage { bits: [0; WORDS] }
    }

    pub fn add(&mut self, range: &Range) {
        let (start, end) = range.bounds();
        for i in usize::from(start)..=usize::from(end) {
            self.bits[i / 64] |= 1 << (i % 64);
        }
    }

    pub fn ayat(&self) -> u16 {
        self.bits.iter().map(|word| word.count_ones() as u16).sum()
    }

    /// (memorised, total) ayat of each section that begins at `starts`.
    fn sections<'a>(&'a self, starts: &'a [u16]) -> impl Iterator<Item = (usize, usize)> + 'a {
        let ends = starts.iter().skip(1).map(|&s| usize::from(s)).chain([AYAT]);
        starts.iter().zip(ends).map(|(&start, end)| {
            let start = usize::from(start);
            let known = (start..end)
                .filter(|&i| self.bits[i / 64] & (1 << (i % 64)) != 0)
                .count();
            (known, end - start)
        })
    }

    fn fraction_sum(&self, starts: &[u16]) -> f64 {
        self.sections(starts)
            .map(|(known, total)| known as f64 / total as f64)
            .sum()
    }

    /// Estimated memorised pages: the memorised share of each page, summed.
    pub fn pages(&self) -> f64 {
        self.fraction_sum(&data().page_starts)
    }

    /// Estimated memorised juz: the memorised share of each juz, summed.
    pub fn juz(&self) -> f64 {
        self.fraction_sum(&data().juz_starts)
    }

    /// Juz whose ayat are all memorised.
    pub fn completed_juz(&self) -> Vec<u8> {
        self.sections(&data().juz_starts)
            .zip(1u8..)
            .filter(|((known, total), _)| known == total)
            .map(|(_, juz)| juz)
            .collect()
    }
}

/// One decimal with a comma, half away from zero: 3.456 → "3,5".
pub fn decimal_id(value: f64) -> String {
    format!("{:.1}", (value * 10.0).round() / 10.0).replace('.', ",")
}
