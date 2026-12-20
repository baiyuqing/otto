//! Fence closing rules and heading recognition of the report section index.

use super::heading_index;

const PREAMBLE: &str =
    "# Report index\n\nLine numbers refer to final.md. Use read offset/limit for a section.\n\n";

fn index_of(lines: &[&str]) -> String {
    let entries: String = lines
        .iter()
        .map(|line| format!("- line {line}\n"))
        .collect();
    format!("{PREAMBLE}{entries}")
}

/// A fence closes only on the same marker character, at least as long as the
/// opening run, with nothing but whitespace after it. A heading inside an
/// open fence is code, not a section.
#[test]
fn a_fence_closes_only_on_a_matching_bare_marker_run() {
    let cases: &[(&str, &str)] = &[
        // A different marker character does not close a backtick fence.
        ("```\n~~~\n# inside\n```\n# after", "5: after"),
        // A shorter run of the same marker does not close the fence.
        ("````\n```\n# inside\n````\n# after", "5: after"),
        // A run followed by an info string does not close the fence.
        ("```\n``` info\n# inside\n```\n# after", "5: after"),
        // A longer run with trailing spaces does close it.
        ("```\n# inside\n`````  \n# after", "4: after"),
    ];
    for (report, entry) in cases {
        assert_eq!(heading_index(report), index_of(&[entry]), "{report:?}");
    }
}

/// An ATX heading has one to six `#` followed by a space.
#[test]
fn only_one_to_six_hashes_followed_by_a_space_are_headings() {
    let report = "#tag\n####### seven\n###### six\n  ## indented\nplain";

    assert_eq!(heading_index(report), index_of(&["3: six", "4: indented"]));
}

#[test]
fn a_report_without_headings_has_only_the_preamble() {
    assert_eq!(heading_index("text\nmore text\n"), PREAMBLE);
}
