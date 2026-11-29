use sift_query_algorithm::{
    BoundedLruMap, FNV1A_64_OFFSET_BASIS, InvalidCapacity, StableHasher64, TtlLruMap,
};
use std::time::Duration;

#[test]
fn eviction_removes_the_least_recently_used_entry() {
    let mut cache = BoundedLruMap::new(3).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    cache.insert("c", 3);
    // Refresh "a" so the eviction order becomes b, c, a.
    assert_eq!(cache.get(&"a"), Some(&1));
    // Inserting "d" must evict "b", the least recently used key.
    assert!(cache.insert("d", 4));
    assert_eq!(cache.peek(&"b"), None);
    assert_eq!(cache.peek(&"a"), Some(&1));
    assert_eq!(cache.peek(&"c"), Some(&3));
    assert_eq!(cache.peek(&"d"), Some(&4));
}

#[test]
fn peek_does_not_change_eviction_order() {
    let mut cache = BoundedLruMap::new(2).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    assert_eq!(cache.peek(&"a"), Some(&1));
    assert_eq!(cache.peek(&"a"), Some(&1));
    // "a" was only peeked, never promoted, so it is evicted first.
    assert!(cache.insert("c", 3));
    assert_eq!(cache.peek(&"a"), None);
    assert_eq!(cache.peek(&"b"), Some(&2));
}

#[test]
fn replacing_an_existing_key_promotes_it_without_evicting() {
    let mut cache = BoundedLruMap::new(2).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    assert!(!cache.insert("a", 10));
    assert_eq!(cache.len(), 2);
    // "b" is now the least recently used entry.
    assert!(cache.insert("c", 3));
    assert_eq!(cache.peek(&"b"), None);
    assert_eq!(cache.peek(&"a"), Some(&10));
}

#[test]
fn inserting_into_a_full_cache_reports_eviction_exactly_once_per_victim() {
    let mut cache = BoundedLruMap::new(1).unwrap();
    assert!(!cache.insert(1, 1));
    assert!(cache.insert(2, 2));
    assert!(cache.insert(3, 3));
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.peek(&3), Some(&3));
}

#[test]
fn zero_capacity_is_rejected() {
    assert_eq!(
        BoundedLruMap::<u8, u8>::new(0).unwrap_err(),
        InvalidCapacity
    );
    assert_eq!(
        BoundedLruMap::<u8, u8>::new(0).unwrap_err().to_string(),
        "capacity must be greater than zero"
    );
}

#[test]
fn remove_of_missing_key_returns_none_and_keeps_order() {
    let mut cache = BoundedLruMap::new(2).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    assert_eq!(cache.remove(&"missing"), None);
    assert!(cache.insert("c", 3));
    // Nothing was disturbed: "a" is still the least recently used entry.
    assert_eq!(cache.peek(&"a"), None);
    assert_eq!(cache.peek(&"b"), Some(&2));
}

#[test]
fn peek_mru_is_none_for_non_tail_keys() {
    let mut cache = BoundedLruMap::new(3).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    cache.insert("c", 3);
    assert_eq!(cache.peek_mru(&"c"), Some(&3));
    assert_eq!(cache.peek_mru(&"a"), None);
    assert_eq!(cache.peek_mru(&"b"), None);
    assert_eq!(cache.peek_mru(&"missing"), None);
}

#[test]
fn clear_then_insert_reuses_empty_storage() {
    let mut cache = BoundedLruMap::new(2).unwrap();
    cache.insert("a", 1);
    cache.insert("b", 2);
    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.len(), 0);
    assert!(!cache.insert("c", 3));
    assert_eq!(cache.peek(&"c"), Some(&3));
}

#[test]
fn ttl_entry_inserted_before_expiry_of_sibling_still_expires_on_its_own_clock() {
    let mut cache = TtlLruMap::new(4, Duration::from_secs(10)).unwrap();
    cache.insert("old", 1, Duration::ZERO);
    cache.insert("new", 2, Duration::from_secs(9));
    // At t=15 the first entry is 15s old (expired), the second is 6s old (live).
    assert_eq!(cache.get(&"old", Duration::from_secs(15)), None);
    assert_eq!(cache.get(&"new", Duration::from_secs(15)), Some(&2));
}

#[test]
fn ttl_zero_ttl_expires_immediately_even_at_insertion_instant() {
    let mut cache = TtlLruMap::new(2, Duration::ZERO).unwrap();
    cache.insert("a", 1, Duration::from_secs(5));
    assert_eq!(cache.get(&"a", Duration::from_secs(5)), None);
    assert!(cache.is_empty());
}

#[test]
fn ttl_capacity_bound_still_applies_to_live_entries() {
    let mut cache = TtlLruMap::new(2, Duration::from_secs(100)).unwrap();
    cache.insert(1, "a", Duration::ZERO);
    cache.insert(2, "b", Duration::ZERO);
    assert!(cache.insert(3, "c", Duration::ZERO));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get(&1, Duration::ZERO), None);
}

#[test]
fn ttl_remove_returns_value_regardless_of_expiry() {
    let mut cache = TtlLruMap::new(2, Duration::from_secs(1)).unwrap();
    cache.insert("a", 7, Duration::ZERO);
    // Even though the entry would be expired at t=100, remove is time-free.
    assert_eq!(cache.remove(&"a"), Some(7));
    assert_eq!(cache.remove(&"a"), None);
}

#[test]
fn stable_hash_is_deterministic_and_seed_sensitive() {
    let mut first = StableHasher64::default();
    first.write(b"hello");
    let mut second = StableHasher64::default();
    second.write(b"hello");
    assert_eq!(first.finish(), second.finish());

    let mut seeded = StableHasher64::new(FNV1A_64_OFFSET_BASIS ^ 1);
    seeded.write(b"hello");
    assert_ne!(seeded.finish(), first.finish());
}

#[test]
fn stable_hash_distinguishes_byte_order_and_content() {
    let mut ab = StableHasher64::default();
    ab.write(b"ab");
    let mut ba = StableHasher64::default();
    ba.write(b"ba");
    assert_ne!(ab.finish(), ba.finish());

    let mut empty = StableHasher64::default();
    empty.write(b"");
    assert_eq!(empty.finish(), FNV1A_64_OFFSET_BASIS);
}

#[test]
fn stable_hash_delimited_writes_prevent_concatenation_ambiguity() {
    // Without delimiters, write("ab")+write("c") equals write("a")+write("bc").
    let mut concatenated = StableHasher64::default();
    concatenated.write(b"abc");
    let mut split = StableHasher64::default();
    split.write(b"ab");
    split.write(b"c");
    assert_eq!(concatenated.finish(), split.finish());

    // With delimiters the two segmentation choices must differ.
    let mut first = StableHasher64::default();
    first.write_delimited(b"ab");
    first.write_delimited(b"c");
    let mut second = StableHasher64::default();
    second.write_delimited(b"a");
    second.write_delimited(b"bc");
    assert_ne!(first.finish(), second.finish());
}

#[test]
fn stable_hash_incremental_write_matches_single_write() {
    let mut whole = StableHasher64::default();
    whole.write(b"stream");
    let mut chunked = StableHasher64::default();
    chunked.write(b"str");
    chunked.write(b"eam");
    assert_eq!(whole.finish(), chunked.finish());
}
