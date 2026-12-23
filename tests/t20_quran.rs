use openrustsimponpes::quran::{
    Ayah, Coverage, Order, Range, at, decimal_id, first, index, juz_of, next_after,
    next_after_range, page_of, range, surah, surahs,
};

fn a(surah: u8, ayah: u16) -> Ayah {
    Ayah { surah, ayah }
}

fn r(start: Ayah, end: Ayah) -> Range {
    range(start, end).unwrap()
}

fn err(start: Ayah, end: Ayah) -> String {
    range(start, end).err().unwrap()
}

#[test]
fn data_is_complete() {
    assert_eq!(surahs().len(), 114);
    assert_eq!(
        surahs().iter().map(|s| u32::from(s.ayat)).sum::<u32>(),
        6236
    );
    assert!(surahs().iter().map(|s| s.number).eq(1..=114));
    let yasin = surah(36).unwrap();
    assert_eq!((yasin.name, yasin.ayat), ("Yasin", 83));
    assert!(surah(115).is_none());
    assert!(surah(0).is_none());
}

#[test]
fn index_round_trips() {
    assert_eq!(index(a(1, 1)), Some(0));
    assert_eq!(index(a(114, 6)), Some(6235));
    assert_eq!(index(a(2, 1)), Some(7));
    assert_eq!(at(6235), Some(a(114, 6)));
    assert_eq!(at(6236), None);
    assert_eq!(index(a(36, 84)), None);
    assert_eq!(index(a(1, 0)), None);
    for i in 0..6236 {
        assert_eq!(index(at(i).unwrap()), Some(i));
    }
}

#[test]
fn juz_and_page() {
    assert_eq!(juz_of(a(2, 141)), 1);
    assert_eq!(juz_of(a(2, 142)), 2);
    assert_eq!(juz_of(a(78, 1)), 30);
    assert_eq!(page_of(a(1, 1)), 1);
    assert_eq!(page_of(a(2, 1)), 2);
    assert_eq!(page_of(a(114, 1)), 604);
}

#[test]
fn ranges_are_checked() {
    let one = r(a(36, 1), a(36, 12));
    assert_eq!(one.label(), "Yasin 1–12");
    assert_eq!(one.ayat_count(), 12);
    let cross = r(a(67, 25), a(68, 3));
    assert_eq!(cross.label(), "Al-Mulk 25 – Al-Qalam 3");
    assert_eq!(cross.ayat_count(), 9);
    assert_eq!(err(a(36, 1), a(36, 84)), "Surah Yasin hanya 83 ayat");
    assert_eq!(
        err(a(36, 12), a(36, 1)),
        "Ayat akhir harus sama dengan atau setelah ayat awal"
    );
    assert_eq!(err(a(36, 0), a(36, 1)), "Ayat harus 1 atau lebih");
    assert_eq!(err(a(36, 1), a(36, 0)), "Ayat harus 1 atau lebih");
    assert_eq!(err(a(115, 1), a(115, 2)), "Surah tidak dikenal");
    assert_eq!(err(a(1, 1), a(0, 1)), "Surah tidak dikenal");
}

#[test]
fn next_in_order() {
    use Order::{Juz30, Maju};
    assert_eq!(next_after(Maju, a(36, 12)), Some(a(36, 13)));
    assert_eq!(next_after(Maju, a(36, 83)), Some(a(37, 1)));
    assert_eq!(next_after(Maju, a(114, 6)), None);
    assert_eq!(next_after(Juz30, a(1, 7)), Some(a(114, 1)));
    assert_eq!(next_after(Juz30, a(114, 6)), Some(a(113, 1)));
    assert_eq!(next_after(Juz30, a(78, 40)), Some(a(2, 1)));
    assert_eq!(next_after(Juz30, a(77, 50)), None);
    assert_eq!(next_after(Juz30, a(2, 286)), Some(a(3, 1)));
    assert_eq!(next_after(Juz30, a(50, 45)), Some(a(51, 1)));
    for order in [Maju, Juz30] {
        assert_eq!(first(order), a(1, 1));
        assert_eq!(Order::parse(order.as_str()), Some(order));
        let mut at = first(order);
        let mut seen = 1;
        while let Some(next) = next_after(order, at) {
            at = next;
            seen += 1;
        }
        assert_eq!(seen, 6236);
    }
    assert_eq!(Maju.as_str(), "maju");
    assert_eq!(Juz30.as_str(), "juz30");
    assert_eq!(Order::parse("lain"), None);
    assert_eq!(Maju.label(), "Maju (Al-Fatihah sampai An-Nas)");
    assert_eq!(
        Juz30.label(),
        "Juz 30 dulu (An-Nas sampai An-Naba', lalu Al-Baqarah)"
    );
}

#[test]
fn coverage_counts_each_ayah_once() {
    let mut fatihah = Coverage::new();
    fatihah.add(&r(a(1, 1), a(1, 7)));
    assert_eq!(fatihah.pages(), 1.0);

    let mut mixed = Coverage::new();
    mixed.add(&r(a(1, 1), a(1, 7)));
    mixed.add(&r(a(1, 1), a(1, 7)));
    mixed.add(&r(a(78, 1), a(78, 40)));
    assert_eq!(mixed.ayat(), 47);
    assert!(mixed.completed_juz().is_empty());

    let mut juz30 = Coverage::new();
    juz30.add(&r(a(78, 1), a(114, 6)));
    assert_eq!(juz30.completed_juz(), vec![30]);
    assert_eq!(juz30.juz(), 1.0);

    let mut all = Coverage::new();
    all.add(&r(a(1, 1), a(114, 6)));
    assert_eq!(all.ayat(), 6236);
    assert_eq!(all.pages(), 604.0);
    assert_eq!(all.juz(), 30.0);
}

#[test]
fn decimal_format() {
    assert_eq!(decimal_id(3.456), "3,5");
    assert_eq!(decimal_id(0.0), "0,0");
    assert_eq!(decimal_id(12.04), "12,0");
    assert_eq!(decimal_id(0.25), "0,3");
}

/// The auto-fill after a setoran of several surah: in `juz30` the order runs
/// against the mushaf, so the range's end is not where the santri got to.
#[test]
fn next_after_a_range() {
    use Order::{Juz30, Maju};
    let next = |order, start, end| next_after_range(order, &r(start, end));
    assert_eq!(next(Juz30, a(113, 1), a(114, 6)), Some(a(112, 1)));
    assert_eq!(next(Juz30, a(1, 1), a(1, 7)), Some(a(114, 1)));
    assert_eq!(next(Maju, a(113, 1), a(114, 6)), None);
    assert_eq!(next(Juz30, a(77, 1), a(78, 40)), None);
    // The latest surah in the order, partly covered.
    assert_eq!(next(Juz30, a(2, 280), a(3, 4)), Some(a(3, 5)));
    assert_eq!(next(Juz30, a(113, 2), a(113, 3)), Some(a(113, 4)));
    // In mushaf order it is simply what follows the end.
    for (start, end) in [(a(36, 1), a(36, 12)), (a(67, 25), a(68, 3))] {
        assert_eq!(next(Maju, start, end), next_after(Maju, end));
    }
}

#[test]
fn reversed_across_surah_names_the_mushaf_order() {
    // An-Nas down to Al-Ikhlas, the way a juz30 santri recites it.
    assert_eq!(
        err(a(114, 1), a(112, 4)),
        "Tulis menurut urutan mushaf: Surah awal Al-Ikhlas, Surah akhir An-Nas"
    );
    // An invalid ayah is still reported first.
    assert_eq!(err(a(114, 1), a(112, 5)), "Surah Al-Ikhlas hanya 4 ayat");
}
