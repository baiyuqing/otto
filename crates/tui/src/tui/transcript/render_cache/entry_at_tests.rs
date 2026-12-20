//! `entry_at` maps a transcript row to its entry and row within it, and maps
//! separator rows and rows past the end to nothing.

use super::*;
use crate::tui::entries::EntryKind;

fn system(id: &str, raw: &str) -> Entry {
    Entry {
        id: id.to_string(),
        kind: Some(EntryKind::System),
        raw: raw.to_string(),
        ..Entry::default()
    }
}

#[test]
fn separator_rows_and_rows_past_the_end_belong_to_no_entry() {
    let entries = [system("a", "first\n\nsecond"), system("b", "third")];
    let mut cache = RenderCache::default();
    cache.sync(&entries, false, 40);
    // Entry 0 has 3 rows (two paragraphs and the blank row between them),
    // then one separator row, then entry 1's single row.
    assert_eq!(cache.entry_len(0), 3);
    assert_eq!(cache.entry_len(1), 1);
    assert_eq!(cache.row_count(), 5);

    let mapped: Vec<Option<(usize, usize)>> = (0..6).map(|row| cache.entry_at(row)).collect();
    assert_eq!(
        mapped,
        [
            Some((0, 0)),
            Some((0, 1)),
            Some((0, 2)),
            None,
            Some((1, 0)),
            None
        ]
    );
}
