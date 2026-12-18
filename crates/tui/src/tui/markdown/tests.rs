use super::{render as render_at_width, *};
use unicode_width::UnicodeWidthStr;

#[test]
fn decoded_controls_in_html_links_and_tables_are_safe_at_narrow_widths() {
    let source = "<span title=\"&#27;\">html\u{1b}</span>\n\n[link](https://example.com/&#27;bad)\n\n| a | b |\n|---|---|\n| &#27;payload | 中文 |";
    for width in [0, 1, 8, 30] {
        let text = render_at_width(source, width);
        let flat = flat_text(&text);
        let letters: String = flat.chars().filter(|c| c.is_alphabetic()).collect();
        assert!(
            letters.contains("payload"),
            "cell content lost at width {width}: {flat:?}"
        );
        assert!(flat.contains("link"));
        assert!(
            !flat
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        );
    }
}

#[test]
fn incomplete_fences_preserve_streamed_code_and_literal_quote_markers() {
    for source in ["```rust\n> literal\n  code", "```\n> literal\n  code"] {
        let text = render(source);
        let flat = flat_text(&text);
        assert!(flat.contains("> literal"));
        assert!(flat.contains("  code"));
        assert!(!flat.contains("│ literal"));
    }
}

fn render(source: &str) -> Text<'static> {
    render_at_width(source, 80)
}

/// Every span's text, concatenated, in document order. Enough to check
/// content and control-character safety without pinning exact layout.
fn flat_text(text: &Text<'_>) -> String {
    let mut out = String::new();
    for (index, line) in text.lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for span in &line.spans {
            out.push_str(&span.content);
        }
    }
    out
}

fn rows(text: &Text<'_>) -> Vec<String> {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

/// The text of every span carrying `Modifier::BOLD`, in order.
fn bold_pieces(text: &Text<'_>) -> Vec<String> {
    text.lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.add_modifier.contains(Modifier::BOLD))
        .map(|span| span.content.to_string())
        .collect()
}

#[test]
fn a_heading_is_bold_colored_and_on_its_own_line_without_a_hash_prefix() {
    let text = render("# Title\n\nbody");
    assert_eq!(
        rows(&text),
        ["Title", "", "body"],
        "heading and body must occupy separate rows"
    );
    let heading = text.lines[0]
        .spans
        .iter()
        .find(|span| !span.content.is_empty())
        .unwrap();
    assert!(
        text.lines[0]
            .style
            .patch(heading.style)
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(
        text.lines[0].style.patch(heading.style).fg,
        Some(Color::Cyan)
    );
}

#[test]
fn a_cjk_heading_has_no_hash_prefix_and_keeps_its_style() {
    let text = render("# 标题");
    assert_eq!(rows(&text), ["标题"]);
    let heading = text.lines[0]
        .spans
        .iter()
        .find(|span| !span.content.is_empty())
        .unwrap();
    assert!(
        text.lines[0]
            .style
            .patch(heading.style)
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(
        text.lines[0].style.patch(heading.style).fg,
        Some(Color::Cyan)
    );
}

#[test]
fn bold_next_to_cjk_punctuation_in_a_heading_has_no_asterisks() {
    let text = render("## **结论：**正文");
    assert_eq!(rows(&text), ["结论：正文"]);
    assert!(!flat_text(&text).contains("**"));
}

#[test]
fn bold_closed_by_cjk_punctuation_before_text_renders_bold() {
    for (source, plain, bold) in [
        ("**粗体：**文字", "粗体：文字", "粗体："),
        ("这是**“粗体”**文字", "这是“粗体”文字", "“粗体”"),
        ("所以**这样做。**然后", "所以这样做。然后", "这样做。"),
    ] {
        let text = render(source);
        assert_eq!(flat_text(&text), plain, "{source}");
        assert_eq!(bold_pieces(&text), [bold], "{source}");
    }
}

#[test]
fn bold_the_parser_recognises_still_renders_bold_without_asterisks() {
    let text = render("这是**粗体**文字");
    assert_eq!(flat_text(&text), "这是粗体文字");
    assert_eq!(bold_pieces(&text), ["粗体"]);
}

#[test]
fn delimiters_without_a_valid_pair_stay_literal() {
    for source in ["2**10", "a ** b", "**a ** b", "a**"] {
        let text = render(source);
        assert_eq!(flat_text(&text), source, "{source}");
        assert!(bold_pieces(&text).is_empty(), "{source}");
    }
}

#[test]
fn entities_and_escaped_backslashes_are_handled_in_delimiters() {
    let text = render("&ast;&ast;x&ast;&ast;");
    assert_eq!(flat_text(&text), "**x**");
    assert!(bold_pieces(&text).is_empty());

    let text = render("\\\\**粗体：**文字");
    assert_eq!(flat_text(&text), "\\粗体：文字");
    assert_eq!(bold_pieces(&text), ["粗体："]);
}

#[test]
fn escaped_asterisks_are_not_delimiters() {
    let text = render("\\*\\*不是粗体\\*\\*");
    assert_eq!(flat_text(&text), "**不是粗体**");
    assert!(bold_pieces(&text).is_empty());
}

#[test]
fn code_spans_and_code_blocks_keep_their_asterisks() {
    let text = render("`**code**`");
    assert_eq!(flat_text(&text), "**code**");
    assert!(bold_pieces(&text).is_empty());

    let text = render("```\n**x：**y\n```");
    assert_eq!(rows(&text), ["  **x：**y"]);
    assert!(bold_pieces(&text).is_empty());
}

#[test]
fn inline_code_splits_the_run_so_the_asterisks_around_it_stay_literal() {
    let text = render("**用 `x`：**文字");
    assert_eq!(flat_text(&text), "**用 x：**文字");
    assert!(bold_pieces(&text).is_empty());
}

#[test]
fn link_text_with_asterisks_is_not_altered() {
    let text = render("[**链接：**文字](https://example.com)");
    let flat = flat_text(&text);
    assert!(flat.contains("**链接：**文字"), "{flat}");
}

#[test]
fn table_cells_keep_their_asterisks() {
    let text = render("| a |\n|---|\n| **x：**y |");
    assert!(flat_text(&text).contains("**x：**y"));
}

#[test]
fn bold_pairing_applies_in_list_items_and_blockquotes() {
    let text = render("- **a：**b\n\n> **c：**d");
    assert_eq!(rows(&text), ["- a：b", "", "│ c：d"]);
    assert_eq!(bold_pieces(&text), ["a：", "c："]);
}

#[test]
fn emphasis_and_strong_and_strikethrough_set_modifiers() {
    let text = render("*em* **strong** ~~gone~~");
    let styled: Vec<_> = text.lines[0]
        .spans
        .iter()
        .filter(|span| !span.content.trim().is_empty())
        .map(|span| (span.content.as_ref(), span.style.add_modifier))
        .collect();
    assert_eq!(
        styled,
        [
            ("em", Modifier::ITALIC),
            ("strong", Modifier::BOLD),
            ("gone", Modifier::CROSSED_OUT),
        ],
        "styles must match their text"
    );
}

#[test]
fn inline_code_is_not_escaped_as_a_markdown_span_but_kept_literal() {
    let text = render("use `value * 2` here");
    assert_eq!(flat_text(&text), "use value * 2 here");
    assert!(
        text.lines[0].spans.iter().any(|span| {
            span.content == "value * 2"
                && span.style.fg == Some(Color::Yellow)
                && span.style.bg.is_none()
        }),
        "inline code must retain its distinct style"
    );
}

#[test]
fn an_unordered_list_gets_dash_bullets_and_a_nested_item_indents() {
    let text = render("- one\n  - two");
    let flat = flat_text(&text);
    assert!(flat.contains("- one"));
    assert!(flat.contains("  - two"));
}

#[test]
fn an_ordered_list_numbers_items_in_order() {
    let text = render("1. first\n2. second");
    let rows: Vec<String> = text
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        ["1. first", "2. second"],
        "ordered list rows must remain in order"
    );
}

#[test]
fn a_fenced_code_block_keeps_its_own_lines_and_shows_the_language() {
    let text = render("```rust\nfn main() {}\nfn helper() {}\n```");
    let rows: Vec<String> = text
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        ["rust", "  fn main() {}", "  fn helper() {}"],
        "code block rows must stay separate"
    );
}

#[test]
fn a_link_shows_its_text_and_its_destination() {
    let text = render("[Read the guide](https://example.com/docs)");
    let flat = flat_text(&text);
    assert!(
        flat.contains("Read the guide"),
        "link label must be visible"
    );
    assert!(flat.contains("https://example.com/docs"));
}

#[test]
fn an_autolink_does_not_repeat_its_own_url() {
    let text = render("<https://example.com>");
    let flat = flat_text(&text);
    assert_eq!(flat.matches("https://example.com").count(), 1);
}

#[test]
fn a_table_renders_a_header_separator_and_aligned_body() {
    let text = render("| a | bb |\n|---|---:|\n| 1 | 2 |");
    let rows: Vec<String> = text
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [
            "┌───┬────┐",
            "│ a │ bb │",
            "├───┼────┤",
            "│ 1 │  2 │",
            "└───┴────┘"
        ],
        "table separator and alignment must be visible"
    );
}

#[test]
fn cjk_table_columns_use_display_width_and_bold_headers() {
    let text = render(
        "| 元素 | effect |\n|---|---:|\n| 标题 | 中文 |\n| inline | ok |\n| 行内代码 | code |",
    );
    let lines = rows(&text);
    let width = lines[0].width();
    assert!(lines.iter().all(|line| line.width() == width), "{lines:?}");
    let positions: Vec<Vec<usize>> = lines
        .iter()
        .filter(|line| line.starts_with('│'))
        .map(|line| {
            line.char_indices()
                .filter(|(_, ch)| *ch == '│')
                .map(|(index, _)| line[..index].width())
                .collect()
        })
        .collect();
    assert!(
        positions
            .iter()
            .all(|positions| positions == &vec![0, 11, 20]),
        "{positions:?}"
    );
    assert!(
        text.lines[1]
            .spans
            .iter()
            .any(|span| span.content.contains("元素")
                && span.style.add_modifier.contains(Modifier::BOLD))
    );
    let aligned = rows(&render("| center | right |\n|:---:|---:|\n| 中文 | 中文 |"));
    assert!(
        aligned.iter().any(|line| line.contains(" 中文 ")),
        "{aligned:?}"
    );
}

#[test]
fn a_blockquote_prefixes_every_line_with_the_quote_marker() {
    let text = render("> first\n>\n> second");
    let rows: Vec<String> = text
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        ["│ first", "│ ", "│ second"],
        "each quoted paragraph needs a marker"
    );
}

#[test]
fn code_boundaries_preserve_indentation_and_empty_lines() {
    let text = render("```rust\nfn main() {\n    run();\n\n\n}\n```\n\nbody");
    assert_eq!(
        rows(&text),
        [
            "rust",
            "  fn main() {",
            "      run();",
            "",
            "",
            "  }",
            "",
            "body"
        ]
    );
    assert!(render("```\n```").lines.is_empty());
}

#[test]
fn mixed_markdown_keeps_its_hierarchy_on_the_transcript_screen() {
    use crate::tui::entries::{Entry, EntryKind};
    use crate::tui::transcript;
    use ratatui::{
        buffer::Buffer,
        layout::Rect,
        widgets::{Paragraph, Widget},
    };

    let source = "# 标题\n\n- **第一项**\n  - 子项\n\n> 引用\n\n```rust\nfn main() {\n    run();\n}\n```\n\n`cargo test`";
    let entry = Entry {
        kind: Some(EntryKind::Assistant),
        raw: source.into(),
        ..Default::default()
    };
    let lines = transcript::entry_lines(&entry, false, 60);
    let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 30));
    Paragraph::new(Text::from(lines)).render(buffer.area, &mut buffer);
    let screen: Vec<String> = (0..30)
        .map(|y| {
            (0..60)
                .filter(|&x| {
                    x == 0 || unicode_width::UnicodeWidthStr::width(buffer[(x - 1, y)].symbol()) < 2
                })
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    assert!(
        screen.iter().any(|line| line == "      - 子项"),
        "{screen:?}"
    );
    assert!(
        screen.iter().any(|line| line == "        run();"),
        "{screen:?}"
    );
    for visible in ["│ 引用", "rust"] {
        assert!(
            screen.iter().any(|line| line.contains(visible)),
            "{screen:?}"
        );
    }
    let heading = buffer
        .content
        .iter()
        .find(|cell| cell.symbol() == "标")
        .unwrap();
    assert!(heading.modifier.contains(Modifier::BOLD));
    assert_eq!(heading.fg, Color::Cyan);
    let code = buffer
        .content
        .iter()
        .find(|cell| cell.symbol() == "c")
        .unwrap();
    assert_eq!(code.fg, Color::Yellow);
    assert_eq!(code.bg, Color::Reset);
    let block = buffer
        .content
        .iter()
        .find(|cell| cell.symbol() == "f")
        .unwrap();
    assert_eq!(block.bg, Color::Reset);
}

// This renderer never produces ANSI in the first place, so the property
// checked here is that no raw control byte from a hostile document ever
// reaches a `Span`'s text, while ordinary visible content and link/code
// semantics survive intact.
#[test]
fn malicious_documents_lose_no_raw_controls_but_keep_their_visible_content() {
    let input = "safe bold **text**\n\
        direct \u{1b}]52;c;direct\u{7} and \u{9d}52;c;c1-direct\u{9c}\n\
        entity &#27;]52;c;decimal&#7;\n\
        [docs](https://example.com/docs?a=1)\n\
        `&copy;` and `&#27;`";
    let text = render(input);
    let flat = flat_text(&text);

    for forbidden in ['\u{1b}', '\u{7}', '\u{9d}', '\u{9c}'] {
        assert!(
            !flat.contains(forbidden),
            "raw control {forbidden:?} survived escaping: {flat:?}"
        );
    }
    assert!(flat.contains("safe bold"));
    assert!(flat.contains("text"));
    assert!(flat.contains("docs"));
    assert!(flat.contains("https://example.com/docs?a=1"));
    assert!(flat.contains("&copy;"));
    assert!(flat.contains("&#27;"));
}

#[test]
fn raw_html_is_shown_as_literal_escaped_text_never_interpreted() {
    let text = render("before <script>alert(1)</script> after");
    let flat = flat_text(&text);
    assert!(flat.contains("<script>"));
    assert!(flat.contains("alert(1)"));
}

fn code_rows(source: &str, width: usize) -> Vec<String> {
    rows(&render_at_width(source, width))
}

#[test]
fn fenced_code_has_a_language_label_indented_rows_and_no_closing_row() {
    let text = render("```rust\nfn a() {}\n    b();\n```\n\nafter");
    assert_eq!(
        rows(&text),
        ["rust", "  fn a() {}", "      b();", "", "after"]
    );
    assert!(
        text.lines[0].spans[0]
            .style
            .add_modifier
            .contains(Modifier::DIM)
    );
    assert_eq!(text.lines[0].spans[0].style.fg, None);
    assert_eq!(
        text.lines[1].spans.last().unwrap().style.fg,
        Some(Color::Yellow)
    );
    assert_eq!(
        text.lines[2].spans.last().unwrap().style.fg,
        Some(Color::Yellow)
    );
}

#[test]
fn code_without_a_language_has_no_label_row() {
    assert_eq!(code_rows("```\none\n```", 80), ["  one"]);
    assert_eq!(
        code_rows("para\n\n    one\n    two", 80),
        ["para", "", "  one", "  two"]
    );
    assert!(code_rows("```\n```", 80).is_empty());
}

#[test]
fn code_in_lists_and_quotes_keeps_prefixes_before_the_indent() {
    assert_eq!(
        code_rows("- item\n\n  ```py\n  x = 1\n\n  y\n  ```", 80),
        ["- item", "", "  py", "    x = 1", "", "    y"]
    );
    assert_eq!(code_rows("> ```sh\n> ls\n> ```", 80), ["│ sh", "│   ls"]);
}

#[test]
fn long_code_lines_wrap_at_any_column_without_losing_characters() {
    let line = "let value = compute(alpha,  beta, gamma) + delta_epsilon;";
    let source = format!("```\n{line}\n```");
    let text = render_at_width(&source, 20);
    let out = rows(&text);
    assert!(out.len() > 2);
    for row in &out {
        assert!(row.starts_with("  "), "{row:?}");
        assert!(row.width() <= 20, "{row:?}");
    }
    let joined: String = out.iter().map(|row| &row[2..]).collect();
    assert_eq!(joined, line);

    let nested = rows(&render_at_width(
        &format!("- a\n\n  ```\n  {line}\n  ```"),
        20,
    ));
    for row in &nested[2..] {
        assert!(row.starts_with("    "), "{row:?}");
        assert!(row.width() <= 20, "{row:?}");
    }
    let joined: String = nested[2..].iter().map(|row| &row[4..]).collect();
    assert_eq!(joined, line);
}

#[test]
fn cjk_code_lines_wrap_by_display_width() {
    let line = "中文代码很长一行abc中";
    let out = code_rows(&format!("```\n{line}\n```"), 9);
    for row in &out {
        assert!(row.width() <= 9, "{row:?}");
    }
    assert_eq!(out[0], "  中文代");
    let joined: String = out.iter().map(|row| &row[2..]).collect();
    assert_eq!(joined, line);
}

#[test]
fn no_output_span_contains_the_code_fence_sentinel() {
    for source in [
        "```rust\na\n```",
        "    x",
        "> ```\n> y\n> ```",
        "```\n\u{1}otto-code\u{1}\n```",
    ] {
        for line in &render(source).lines {
            for span in &line.spans {
                assert!(!span.content.contains('\u{1}'), "{source:?}");
            }
        }
    }
}

#[test]
fn copying_a_rendered_code_block_removes_the_display_indent() {
    use crate::tui::gutter::{BULLET_MARK, block, strip_gutters};
    let text = render("```rust\nfn a() {\n    b();\n}\n```");
    let shown = block(&text.lines, BULLET_MARK, Style::default(), 40);
    let copied = strip_gutters(&rows(&Text::from(shown)).join("\n"));
    assert_eq!(copied, "rust\nfn a() {\n    b();\n}");
}

#[test]
fn copying_a_reply_that_starts_with_an_unlabelled_code_block_restores_its_lines() {
    use crate::tui::gutter::{BULLET_MARK, block, strip_gutters};
    let text = render("```\nfn a() {\n    b();\n}\n```");
    let shown = block(&text.lines, BULLET_MARK, Style::default(), 40);
    let copied = strip_gutters(&rows(&Text::from(shown)).join("\n"));
    assert_eq!(copied, "fn a() {\n    b();\n}");
}

#[test]
fn code_in_quotes_uses_the_quote_bar_and_keeps_literal_angle_brackets() {
    assert_eq!(
        code_rows("> ```\n> a > b\n>\n> c\n> ```", 80),
        ["│   a > b", "│ ", "│   c"]
    );
    assert_eq!(
        code_rows("> > ```sh\n> > a\n> > ```", 80),
        ["││ sh", "││   a"]
    );
}

#[test]
fn long_quoted_code_rows_all_start_with_the_quote_bar() {
    let out = code_rows("> ```\n> abcdefghijklmnopqrstuvwxyz\n> ```", 12);
    assert!(out.len() > 2);
    for row in &out {
        assert!(row.starts_with("│   "), "{row:?}");
        assert!(row.width() <= 12, "{row:?}");
    }
    let joined: String = out
        .iter()
        .map(|row| &row[row.find("   ").unwrap() + 3..])
        .collect();
    assert_eq!(joined, "abcdefghijklmnopqrstuvwxyz");
}

#[test]
fn a_code_block_quote_bar_is_styled_like_an_ordinary_quote_bar() {
    let ordinary = render("> text");
    let quoted = render("> ```sh\n> a\n>\n> b\n> ```");
    let bar = &ordinary.lines[0].spans[0];
    assert_eq!(bar.content, "│");
    for line in &quoted.lines {
        assert_eq!(line.spans[0].content, "│");
        assert_eq!(line.spans[0].style, bar.style);
    }
    assert_eq!(
        quoted.lines[1].spans.last().unwrap().style.fg,
        Some(Color::Yellow)
    );
}

#[test]
fn copying_quoted_code_keeps_the_quote_bar_like_quoted_text() {
    use crate::tui::gutter::{BULLET_MARK, block, strip_gutters};
    let copy = |source: &str| {
        let text = render(source);
        let shown = block(&text.lines, BULLET_MARK, Style::default(), 40);
        strip_gutters(&rows(&Text::from(shown)).join("\n"))
    };
    assert_eq!(copy("> one\n>\n> two"), "│ one\n│ \n│ two");
    assert_eq!(copy("> ```\n> a\n>\n> b\n> ```"), "│   a\n│ \n│   b");
}

#[test]
fn nested_quotes_show_one_bar_per_level() {
    assert_eq!(rows(&render("> > x")), ["││ x"]);
    assert_eq!(rows(&render("> > > x")), ["│││ x"]);
    assert_eq!(
        rows(&render("> > one\n> >\n> > two")),
        ["││ one", "││ ", "││ two"]
    );
    assert_eq!(
        rows(&render("> outer\n>\n> > inner")),
        ["│ outer", "│ ", "││ inner"]
    );
}

#[test]
fn a_literal_angle_bracket_after_the_bars_stays_literal() {
    assert_eq!(rows(&render("> > \\> x")), ["││ > x"]);
    assert_eq!(rows(&render("> \\> x")), ["│ > x"]);
    assert_eq!(rows(&render("\\> x")), ["> x"]);
}

#[test]
fn code_and_text_bars_match_at_depth_two() {
    let text = render("> > x");
    let code = render("> > ```\n> > a\n> > ```");
    assert_eq!(rows(&code), ["││   a"]);
    for index in 0..2 {
        assert_eq!(code.lines[0].spans[index].content, "│");
        assert_eq!(
            code.lines[0].spans[index].style,
            text.lines[0].spans[index].style
        );
    }
}
