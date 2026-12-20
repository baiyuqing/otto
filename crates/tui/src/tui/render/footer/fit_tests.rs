//! Exact footer rows at the widths where a field starts or stops fitting.
//!
//! The fixture pins every footer field, so each row is known text:
//! the identity ` ws   m1  ` (workspace and model pills, 10 columns), the
//! context `Context —/1k` (12 columns) with its 9-column bar, the usage
//! `Usage in 0 out 0 Cache —` (24 columns) and the optional fields
//! ` | MANUAL` (9), ` | sb · write · no-net` (22), ` | thinking default` (19)
//! and ` | /session · s1` (16). Every glyph used is one column wide.

use std::time::Duration;

use otto_core::approval::{ApprovalMode, ApprovalPolicy};
use otto_sandbox::info::{SandboxMode, SandboxNetwork};
use otto_usage::{RecordedUsage, TokenPair};

use super::*;

const IDENTITY: &str = " ws   m1  ";
const CONTEXT: &str = "Context —/1k";
const BAR: &str = " ▱▱▱▱▱▱▱▱";
const USAGE: &str = "Usage in 0 out 0 Cache —";
const MANUAL: &str = " | MANUAL";
const SANDBOX: &str = " | sb · write · no-net";
const THINKING: &str = " | thinking default";
const SESSION: &str = " | /session · s1";
/// `context_bar` output for the unknown context, followed by the model pill.
const CONTEXT_THEN_MODEL: &str = "Context —/1k  m1 ";

fn app() -> App {
    let remote = crate::tui::attach::Remote::offline(Vec::new());
    let mut app = App::new(&crate::tui::app::Backend::Attach(&remote));
    app.status = None;
    app.tasks.clear();
    app.last_llm = None;
    app.usage = Default::default();
    app.cache_breakdown_complete = None;
    app.info.workspace = "/work/ws".into();
    app.info.model = "m1".into();
    app.info.context_window = 1000;
    app.info.context_input_tokens = 0;
    app.info.context_input_tokens_present = false;
    app.info.context_input_tokens_pending = false;
    app.info.recorded_usage = None;
    app.info.approval_mode = ApprovalMode::Manual;
    app.info.approval_settings.policy = ApprovalPolicy::OnRequest;
    app.info.sandbox.mode = SandboxMode::Seatbelt;
    app.info.sandbox.network = SandboxNetwork::Denied;
    app.info.sandbox.bash_available = true;
    app.info.thinking = String::new();
    app.info.session_id = "s1".into();
    app
}

/// 12k in, 3k out, half of the input cached, split 8k/1k main, 3k/1.5k
/// sub-agents and 1k/500 other.
fn recorded() -> RecordedUsage {
    RecordedUsage {
        total: TokenPair {
            input: 12_000,
            output: 3000,
        },
        main: TokenPair {
            input: 8000,
            output: 1000,
        },
        children: TokenPair {
            input: 3000,
            output: 1500,
        },
        other: TokenPair {
            input: 1000,
            output: 500,
        },
        cached_input_tokens: Some(6000),
    }
}

const RECORDED_USAGE: &str = "Usage in 12k out 3k Cache 50.0%";
const BREAKDOWN: &str = " | Main ↓8k ↑1k · Sub ↓3k ↑1.5k · Other ↓1k ↑500";

/// The footer drawn at `width`, one string per row, padded with spaces to
/// the full width.
fn drawn(app: &App, width: u16) -> Vec<String> {
    let height = Footer::new(app).height(width);
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    Footer::new(app).render(area, &mut buffer);
    (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

/// `text` padded with spaces to `width` columns.
fn padded(text: &str, width: u16) -> String {
    let fill = usize::from(width).saturating_sub(UnicodeWidthStr::width(text));
    format!("{text}{}", " ".repeat(fill))
}

fn status() -> String {
    format!("{IDENTITY}{CONTEXT}{BAR}")
}

#[test]
fn the_fixture_fields_have_the_widths_the_boundaries_are_computed_from() {
    for (text, width) in [
        (IDENTITY, 10),
        (CONTEXT, 12),
        (BAR, 9),
        (USAGE, 24),
        (MANUAL, 9),
        (SANDBOX, 22),
        (THINKING, 19),
        (SESSION, 16),
        (RECORDED_USAGE, 31),
        (BREAKDOWN, 48),
    ] {
        assert_eq!(UnicodeWidthStr::width(text), width, "{text:?}");
    }
}

/// One row needs the status, the ` | ` separator and the usage; one column
/// less moves the usage to a second row.
#[test]
fn status_and_usage_share_a_row_only_when_the_separator_fits_too() {
    let app = app();
    let one_row = format!("{} | {USAGE}", status());
    assert_eq!(UnicodeWidthStr::width(one_row.as_str()), 58);

    assert_eq!(drawn(&app, 58), [one_row]);
    assert_eq!(
        drawn(&app, 57),
        [
            padded(&format!("{}{MANUAL}", status()), 57),
            padded(USAGE, 57)
        ]
    );
}

/// The optional fields follow in priority order; each is shown whole or not
/// at all.
#[test]
fn an_optional_field_is_shown_only_when_all_of_it_fits() {
    let app = app();
    let base = format!("{} | {USAGE}", status());
    let with_mode = format!("{base}{MANUAL}");
    assert_eq!(UnicodeWidthStr::width(with_mode.as_str()), 67);

    assert_eq!(drawn(&app, 66), [padded(&base, 66)]);
    assert_eq!(drawn(&app, 67), std::slice::from_ref(&with_mode));
    assert_eq!(drawn(&app, 88), [padded(&with_mode, 88)]);
    assert_eq!(drawn(&app, 89), [format!("{with_mode}{SANDBOX}")]);
}

/// `last LLM` comes before the optional fields and is also shown whole or
/// not at all; when it does not fit, the next field may still fit.
#[test]
fn last_llm_is_shown_only_when_all_of_it_fits() {
    let mut app = app();
    app.last_llm = Some(Duration::from_millis(1500));
    let base = format!("{} | {USAGE}", status());
    let timing = " | last LLM 1.5s";

    assert_eq!(drawn(&app, 74), [format!("{base}{timing}")]);
    assert_eq!(drawn(&app, 73), [padded(&format!("{base}{MANUAL}"), 73)]);
}

/// The recorded usage breakdown is the last field of a single row and is
/// left out when it does not fit after the optional fields.
#[test]
fn the_usage_breakdown_ends_a_single_row_when_it_fits() {
    let mut app = app();
    app.info.recorded_usage = Some(recorded());
    let full = format!(
        "{} | {RECORDED_USAGE}{MANUAL}{SANDBOX}{THINKING}{SESSION}",
        status()
    );
    assert_eq!(UnicodeWidthStr::width(full.as_str()), 131);

    assert_eq!(drawn(&app, 179), [format!("{full}{BREAKDOWN}")]);
    assert_eq!(drawn(&app, 178), [padded(&full, 178)]);
}

/// On two rows the breakdown follows the usage on the second row when it
/// fits there. A 40-column model name keeps the status too wide for one row.
#[test]
fn the_usage_breakdown_follows_the_usage_on_the_second_row_when_it_fits() {
    let mut app = app();
    app.info.recorded_usage = Some(recorded());
    let model = "m".repeat(40);
    app.info.model = model.clone();
    let status = format!(" ws   {model}  {CONTEXT}{BAR}{MANUAL}");
    assert_eq!(UnicodeWidthStr::width(status.as_str()), 78);
    let usage = format!("{RECORDED_USAGE}{BREAKDOWN}");
    assert_eq!(UnicodeWidthStr::width(usage.as_str()), 79);

    assert_eq!(drawn(&app, 79), [padded(&status, 79), usage]);
    assert_eq!(drawn(&app, 78), [status, padded(RECORDED_USAGE, 78)]);
}

/// Identity and context fit exactly: both stay. One column less, the
/// context comes first and the model follows only with room for its pill
/// and the space before it.
#[test]
fn context_replaces_the_identity_only_when_both_do_not_fit() {
    let app = app();
    assert_eq!(drawn(&app, 22)[0], format!("{IDENTITY}{CONTEXT}"));
    assert_eq!(drawn(&app, 21)[0], padded(CONTEXT_THEN_MODEL, 21));
    assert_eq!(drawn(&app, 17)[0], CONTEXT_THEN_MODEL);
    assert_eq!(drawn(&app, 16)[0], padded(CONTEXT, 16));
    for width in [22, 21, 17, 16] {
        assert_eq!(drawn(&app, width).len(), 2, "{width}");
    }
}

/// A warning is cut to the columns left after the identity and context; it
/// replaces the identity only when fewer than 8 warning columns would remain.
#[test]
fn a_warning_is_cut_to_the_remaining_columns_before_the_identity_is_dropped() {
    let mut app = app();
    app.status = Some("Disconnected".into());

    assert_eq!(
        drawn(&app, 33)[0],
        format!(" Disconne  {IDENTITY}{CONTEXT}"),
        "8 warning columns remain beside the identity"
    );
    assert_eq!(
        drawn(&app, 32)[0],
        padded(&format!(" Disconnected  {CONTEXT}"), 32),
        "the identity is dropped and the whole warning fits"
    );
}

/// The usage text is shortened to the exponent form only when it is wider
/// than the footer.
#[test]
fn usage_uses_the_exponent_form_only_when_the_counts_do_not_fit() {
    let app = app();
    assert_eq!(
        drawn(&app, 24),
        [padded(&format!("{IDENTITY}{CONTEXT}"), 24), USAGE.into()]
    );
    let exponent = "Usage ↓0.0e0 ↑0.0e0 Cache —";
    assert_eq!(
        drawn(&app, 23)[1],
        exponent.chars().take(23).collect::<String>()
    );
}

/// The bar has 8 cells in total: filled cells for the used share, empty
/// cells for the rest.
#[test]
fn the_context_bar_has_eight_cells_in_total() {
    let mut app = app();
    app.info.context_input_tokens_present = true;
    app.info.context_input_tokens = 500;
    let status = format!("{IDENTITY}Context 500/1k 50.0% ▰▰▰▰▱▱▱▱");
    assert_eq!(UnicodeWidthStr::width(status.as_str()), 39);

    assert_eq!(drawn(&app, 39), [status, padded(USAGE, 39)]);
}
