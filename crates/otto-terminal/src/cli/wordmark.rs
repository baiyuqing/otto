//! The four-row `otto` wordmark that both frontends print when they start.
//! It lives under `cli` for the same reason as `repl::USER_MARK`: `tui` may
//! import `cli`, while `cli` must not import `tui`.

/// Columns left of the wordmark.
pub(crate) const INDENT: &str = "  ";

/// Display width of every wordmark row.
pub(crate) const WIDTH: usize = 25;

/// The wordmark rows, each padded with spaces to [`WIDTH`] columns. Every
/// cell is a space or a block element (`█ ▀ ▄`), one column wide.
pub(crate) const ROWS: [&str; 4] = [
    "        ██    ██         ",
    "▄█▀▀█▄ ▀██▀▀ ▀██▀▀ ▄█▀▀█▄",
    "██  ██  ██    ██   ██  ██",
    "▀█▄▄█▀  ▀█▄▄  ▀█▄▄ ▀█▄▄█▀",
];

/// The wordmark as the line REPL prints it: indented, without trailing
/// spaces, without color and without escape sequences, one `\n` per row.
pub(crate) fn plain_banner() -> String {
    ROWS.iter()
        .map(|row| format!("{INDENT}{}\n", row.trim_end()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn every_row_is_exactly_the_declared_width() {
        for row in ROWS {
            assert_eq!(row.width(), WIDTH, "{row:?}");
        }
    }

    #[test]
    fn the_plain_banner_is_indented_and_has_no_escape_sequence() {
        let banner = plain_banner();
        assert!(banner.starts_with("          ██    ██\n"), "{banner}");
        assert!(
            banner.contains("\n  ▄█▀▀█▄ ▀██▀▀ ▀██▀▀ ▄█▀▀█▄\n"),
            "{banner}"
        );
        assert_eq!(banner.lines().count(), 4);
        assert!(!banner.contains('\x1b'));
    }
}
