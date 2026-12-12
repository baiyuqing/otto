//! Cumulative usage stays visible independently of current context and width.
use super::*;
use otto_core::model::Usage;
use otto_runtime::usage::{RecordedUsage, TokenPair};

#[tokio::test]
async fn usage_and_cache_use_one_wide_row_or_two_narrow_rows() {
    let (_w, _s, mut app) = app_fixture().await;
    app.info.workspace = "/work/sample".into();
    app.info.model = "model-x".into();
    app.info.recorded_usage = Some(RecordedUsage {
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
    });
    // Notification totals must not override the authoritative recorded snapshot.
    app.usage = Usage {
        input_tokens: 999_000,
        output_tokens: 888_000,
        ..Default::default()
    };
    app.cache_breakdown_complete = Some(false);
    app.info.context_input_tokens_present = true;
    app.info.context_input_tokens = 500;
    app.info.context_window = 1000;
    for (width, height) in [(240, 1), (40, 2), (72, 2)] {
        assert_eq!(Footer::new(&app).height(width - SIDE_MARGIN * 2), height);
        let rows = screen_rows(&mut app, width, 8);
        let footer = footer_rows(&app, &rows, width).join("\n");
        assert!(
            footer.contains("Usage in 12k out 3k Cache 50.0%"),
            "{footer}"
        );
        assert!(footer.contains("Context 500/1k 50.0%"), "{footer}");
        assert!(!footer.contains("999k"), "{footer}");
        assert!(!above_status_line(&rows).contains("Usage"), "{rows:?}");
    }
}

#[tokio::test]
async fn cache_rate_preserves_unknown_zero_and_fallback_semantics() {
    let (_w, _s, mut app) = app_fixture().await;
    app.info.recorded_usage = None;
    app.usage = Usage {
        input_tokens: 1000,
        output_tokens: 200,
        cached_input_tokens: 500,
        ..Default::default()
    };
    for (complete, rate) in [(None, "—"), (Some(false), "—"), (Some(true), "50.0%")] {
        app.cache_breakdown_complete = complete;
        assert!(footer_text(&app).contains(&format!("Usage in 1k out 200 Cache {rate}")));
    }
    app.usage.cached_input_tokens = 0;
    assert!(footer_text(&app).contains("Cache 0.0%"));
    app.usage.input_tokens = 0;
    assert!(footer_text(&app).contains("Cache —"));
    app.info.recorded_usage = Some(RecordedUsage {
        total: TokenPair {
            input: 2000,
            output: 300,
        },
        cached_input_tokens: None,
        ..Default::default()
    });
    assert!(footer_text(&app).contains("Usage in 2k out 300 Cache —"));
}

#[tokio::test]
async fn narrow_footer_keeps_context_states_warning_and_composer_separate() {
    let (_w, _s, mut app) = app_fixture().await;
    app.info.context_window = 1000;
    app.status = Some("Disconnected".into());
    app.composer.set_input("draft");
    app.push_system("transcript marker");
    for (pending, present, context) in [
        (false, false, "Context —/1k"),
        (true, true, "Context pending/1k"),
        (false, true, "Context 500/1k 50.0%"),
    ] {
        app.info.context_input_tokens_pending = pending;
        app.info.context_input_tokens_present = present;
        app.info.context_input_tokens = 500;
        let rows = screen_rows(&mut app, 40, 8);
        let footer = footer_rows(&app, &rows, 40);
        assert_eq!(footer.len(), 2);
        assert!(footer[0].contains(context), "{rows:?}");
        assert!(footer[0].contains("Disconnected"), "{rows:?}");
        assert!(footer[1].contains("Usage in 0 out 0 Cache —"), "{rows:?}");
        let above = above_status_line(&rows);
        assert!(above.contains("transcript marker"), "{rows:?}");
        assert!(above.contains("draft"), "{rows:?}");
        assert!(!above.contains("Disconnected"), "{rows:?}");
    }
}
