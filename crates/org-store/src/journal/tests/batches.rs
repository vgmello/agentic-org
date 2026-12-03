use std::{num::NonZeroUsize, sync::Arc};

use super::{fixture, next};
use crate::{Entry, JournalError};

fn nonzero(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

fn ordinals(entries: &[Arc<Entry>]) -> Vec<u64> {
    entries.iter().map(|entry| entry.ordinal()).collect()
}

#[test]
fn contiguous_pages_have_no_missing_or_duplicate_ordinals() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 193);
    let mut found = Vec::new();
    let mut after = 0;
    loop {
        let page = journal
            .after_contiguous_batch(after, 193, nonzero(7), nonzero(usize::MAX))
            .unwrap();
        assert!(page.len() <= 7);
        if page.is_empty() {
            break;
        }
        after = page.last().unwrap().ordinal();
        found.extend(ordinals(&page));
    }
    assert_eq!(found, (1..=193).collect::<Vec<_>>());
}

#[test]
fn page_holds_only_requested_tail_entries_and_stops_at_its_fixed_boundary() {
    let f = fixture();
    let journal = f.create();
    let entries = f.fill(&journal, 512);
    let page = journal
        .after_contiguous_batch(500, 503, nonzero(20), nonzero(usize::MAX))
        .unwrap();
    assert_eq!(ordinals(&page), [501, 502, 503]);
    for (index, entry) in entries.iter().enumerate() {
        let expected = if (500..503).contains(&index) { 3 } else { 2 };
        assert_eq!(Arc::strong_count(entry), expected);
    }
}

#[test]
fn page_never_returns_an_unflushed_entry() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 2);
    let unflushed = next(&journal.head(), &f.identity);
    journal.append(&[unflushed]).unwrap();
    let page = journal
        .after_contiguous_batch(0, 3, nonzero(10), nonzero(usize::MAX))
        .unwrap();
    assert_eq!(ordinals(&page), [1, 2]);
    assert!(journal
        .after_contiguous_batch(2, 3, nonzero(10), nonzero(usize::MAX))
        .unwrap()
        .is_empty());
    journal.flush().unwrap();
    assert_eq!(
        ordinals(
            &journal
                .after_contiguous_batch(2, 3, nonzero(10), nonzero(usize::MAX))
                .unwrap()
        ),
        [3]
    );
}

#[test]
fn byte_budget_is_applied_before_collecting_the_next_entry() {
    let f = fixture();
    let journal = f.create();
    let entries = f.fill(&journal, 4);
    let two_bytes = entries[0].stored().len() + entries[1].stored().len();
    let page = journal
        .after_contiguous_batch(0, 4, nonzero(10), nonzero(two_bytes))
        .unwrap();
    assert_eq!(ordinals(&page), [1, 2]);
    assert_eq!(
        page.iter().map(|entry| entry.stored().len()).sum::<usize>(),
        two_bytes
    );
    let less = journal
        .after_contiguous_batch(0, 4, nonzero(10), nonzero(two_bytes - 1))
        .unwrap();
    assert_eq!(ordinals(&less), [1]);
}

#[test]
fn an_oversized_first_entry_is_returned_alone_so_catchup_progresses() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 3);
    for after in 0..3 {
        let page = journal
            .after_contiguous_batch(after, 3, nonzero(10), nonzero(1))
            .unwrap();
        assert_eq!(ordinals(&page), [after + 1]);
        assert!(page[0].stored().len() <= crate::MAX_ENTRY_BYTES);
    }
}

#[test]
fn a_missing_first_or_middle_entry_is_reported_as_a_gap() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 6);
    journal.inner().retained.remove(2);
    for after in [0, 2] {
        assert_eq!(
            journal.after_contiguous_batch(after, 6, nonzero(10), nonzero(usize::MAX)),
            Err(JournalError::MissingPredecessor { ordinal: 3 })
        );
    }
    // A count-limited page need not inspect the following page; that next read rejects it.
    assert_eq!(
        ordinals(
            &journal
                .after_contiguous_batch(0, 6, nonzero(2), nonzero(usize::MAX))
                .unwrap()
        ),
        [1, 2]
    );
}

#[test]
fn an_empty_or_short_retained_tail_is_not_mistaken_for_caught_up() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 3);
    journal.inner().retained.pop_back();
    assert_eq!(
        journal.after_contiguous_batch(1, 3, nonzero(10), nonzero(usize::MAX)),
        Err(JournalError::MissingPredecessor { ordinal: 3 })
    );
    journal.inner().retained.clear();
    assert_eq!(
        journal.after_contiguous_batch(0, 3, nonzero(10), nonzero(usize::MAX)),
        Err(JournalError::MissingPredecessor { ordinal: 1 })
    );
}

#[test]
fn cursor_at_or_beyond_the_upper_boundary_is_empty_without_wrapping() {
    let f = fixture();
    let journal = f.create();
    f.fill(&journal, 3);
    for (after, through) in [(0, 0), (3, 3), (3, 2), (u64::MAX, u64::MAX)] {
        assert!(journal
            .after_contiguous_batch(after, through, nonzero(10), nonzero(usize::MAX))
            .unwrap()
            .is_empty());
    }
}
