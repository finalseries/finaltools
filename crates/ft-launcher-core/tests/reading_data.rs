//! What the per-character reading data says about the characters the spec's vectors depend on.

use ft_launcher_core::reading::readings;

#[test]
fn readings_have_no_tones_and_no_duplicates() {
    for ch in "微信网易云音乐记事本计算器腾讯会议银行客户端".chars() {
        let r = readings(ch);
        assert!(!r.is_empty(), "{ch} has no reading");
        assert!(r.iter().all(|s| s.chars().all(|c| c.is_ascii_lowercase() || c == 'ü')), "{ch}: {r:?}");
        let mut d = r.clone();
        d.dedup();
        assert_eq!(d.len(), r.len());
    }
}

#[test]
fn both_readings_of_the_vector_polyphones_are_present() {
    // M-24, M-25, R-09: 行 reads hang and xing. M-07, M-08: 乐 reads yue and le.
    assert!(readings('行').contains(&"hang") && readings('行').contains(&"xing"));
    assert!(readings('乐').contains(&"yue") && readings('乐').contains(&"le"));
}

#[test]
fn the_data_lists_a_reading_first_that_the_vectors_do_not_want_in_these_words() {
    // The per-character first reading is not the common reading inside 银行 and 音乐, which is why the
    // word table exists.
    assert_eq!(readings('行').first(), Some(&"xing"));
    assert_eq!(readings('乐').first(), Some(&"le"));
}

#[test]
fn bench_catalog_has_the_benchmark_size_and_is_stable() {
    let a = ft_launcher_core::bench::bench_names(2000);
    assert_eq!(a.len(), 2000);
    assert_eq!(a, ft_launcher_core::bench::bench_names(2000));
}
