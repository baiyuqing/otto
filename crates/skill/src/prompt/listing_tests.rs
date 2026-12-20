//! The `<skills>` section at and around its size limit, the warning that names
//! the detail level, and the text helpers `escape_html` and `truncate_chars`.
//!
//! The user manual (`docs/manual/extensions.md`) bounds the listing to 8 KiB
//! and says entries are shortened before names are omitted.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;

/// The documented listing bound, 8 KiB.
const LIMIT: usize = 8 * 1024;

/// The largest description discovery accepts.
const MAX_DESCRIPTION: usize = 1024;

fn skill(name: &str, description: &str) -> Skill {
    let directory = PathBuf::from(format!("/s/{name}"));
    Skill {
        name: name.to_string(),
        description: description.to_string(),
        contract: None,
        path: directory.join("SKILL.md"),
        directory,
    }
}

fn render(skills: Vec<Skill>) -> (String, Vec<String>) {
    prompt_section(&Catalog { skills }, &BTreeSet::new())
}

/// Skills `skill-0`, `skill-1`, ... whose descriptions are `lengths[i]`
/// characters of `a`.
fn skills_with_lengths(lengths: &[usize]) -> Vec<Skill> {
    lengths
        .iter()
        .enumerate()
        .map(|(index, length)| skill(&format!("skill-{index}"), &"a".repeat(*length)))
        .collect()
}

/// `count` skills whose full-detail section is exactly `target` bytes, with
/// every description within the length discovery accepts.
fn skills_with_full_section_of(target: usize, count: usize) -> Vec<Skill> {
    let mut lengths = vec![1; count];
    let (section, warnings) = render(skills_with_lengths(&lengths));
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut gap = target - section.len();
    for length in &mut lengths {
        let added = gap.min(MAX_DESCRIPTION - *length);
        *length += added;
        gap -= added;
    }
    assert_eq!(gap, 0, "{count} skills cannot reach {target} bytes");
    skills_with_lengths(&lengths)
}

fn full_entry(skill: &Skill) -> String {
    format!(
        "<skill name=\"{}\" location=\"{}\">{}</skill>\n",
        skill.name,
        skill.directory.display(),
        skill.description
    )
}

fn name_only_entry(name: &str) -> String {
    format!("<skill name=\"{name}\"></skill>\n")
}

/// A listing that fits exactly is a listing that fits: full detail, no
/// warning.
#[test]
fn a_full_listing_of_exactly_the_limit_keeps_every_detail_without_a_warning() {
    let skills = skills_with_full_section_of(LIMIT, 8);

    let (section, warnings) = render(skills.clone());

    assert_eq!(section.len(), LIMIT);
    assert_eq!(warnings, Vec::<String>::new());
    for skill in &skills {
        assert!(section.contains(&full_entry(skill)), "{}", skill.name);
    }
}

#[test]
fn one_byte_over_the_limit_drops_locations_and_names_that_level() {
    let skills = skills_with_full_section_of(LIMIT + 1, 8);

    let (section, warnings) = render(skills.clone());

    assert_eq!(
        warnings,
        [
            "skills listing exceeds 8192 bytes; shortened to names and descriptions, without locations"
        ]
    );
    assert!(!section.contains("location="), "{section:.400}");
    for skill in &skills {
        let entry = format!(
            "<skill name=\"{}\">{}</skill>\n",
            skill.name, skill.description
        );
        assert!(section.contains(&entry), "{}", skill.name);
    }
}

/// Ten 1024-character descriptions exceed the limit even without locations,
/// so every description is cut to 120 characters and a single `…`.
#[test]
fn a_listing_of_truncated_descriptions_keeps_120_characters_and_names_that_level() {
    let description = format!("{}{}", "x".repeat(120), "y".repeat(MAX_DESCRIPTION - 120));
    let skills: Vec<Skill> = (0..10)
        .map(|index| skill(&format!("skill-{index}"), &description))
        .collect();

    let (section, warnings) = render(skills);

    assert_eq!(
        warnings,
        ["skills listing exceeds 8192 bytes; shortened to names and truncated descriptions"]
    );
    for index in 0..10 {
        let entry = format!(
            "<skill name=\"skill-{index}\">{}\u{2026}</skill>\n",
            "x".repeat(120)
        );
        assert!(section.contains(&entry), "skill-{index}: {section:.400}");
    }
    assert!(!section.contains("xy"), "{section:.400}");
}

#[test]
fn a_listing_of_names_only_names_that_level() {
    let (section, warnings) = render(skills_with_lengths(&[MAX_DESCRIPTION; 100]));

    assert_eq!(
        warnings,
        ["skills listing exceeds 8192 bytes; shortened to names only"]
    );
    for index in 0..100 {
        let entry = name_only_entry(&format!("skill-{index}"));
        assert!(section.contains(&entry), "skill-{index}");
    }
}

/// Names are kept in order while they fit; an entry that ends exactly at the
/// limit still fits, and the warning names every dropped skill.
#[test]
fn names_that_overflow_the_limit_are_dropped_from_the_first_entry_that_does_not_fit() {
    let probe = skill("a", "d");
    let (section, _) = render(vec![probe.clone()]);
    assert!(section.contains(&full_entry(&probe)), "{section}");
    let budget = LIMIT - (section.len() - full_entry(&probe).len());
    let entry_bytes = name_only_entry("s-0000").len();
    let (kept_count, remainder) = (budget / entry_bytes, budget % entry_bytes);
    let names: Vec<String> = (0..kept_count + 3)
        .map(|index| match index {
            // The first name absorbs the remainder, so the kept entries sum
            // to the budget exactly.
            0 => format!("s-0000{}", "a".repeat(remainder)),
            _ => format!("s-{index:04}"),
        })
        .collect();
    let (kept, dropped) = names.split_at(kept_count);
    let kept_bytes: usize = kept.iter().map(|name| name_only_entry(name).len()).sum();
    assert_eq!(kept_bytes, budget);

    let (section, warnings) = render(names.iter().map(|name| skill(name, "d")).collect());

    assert_eq!(section.len(), LIMIT);
    assert_eq!(
        warnings,
        [format!(
            "skills listing exceeds 8192 bytes even with names only; dropped: {}",
            dropped.join(", ")
        )]
    );
    let last = kept.last().expect("at least one kept name");
    assert!(
        section.ends_with(&format!(
            "{}</available_skills>\n</skills>\n",
            name_only_entry(last)
        )),
        "{}",
        &section[section.len() - 120..]
    );
}

/// The listing uses the five escapes of Go's `html.EscapeString`, apostrophe
/// included.
#[test]
fn an_apostrophe_is_escaped_like_html_escape_string() {
    let (section, warnings) = render(vec![skill("quote", "Don't <stop> & \"go\"")]);

    assert_eq!(warnings, Vec::<String>::new());
    assert!(
        section.contains(">Don&#39;t &lt;stop&gt; &amp; &#34;go&#34;</skill>\n"),
        "{section}"
    );
    assert_eq!(escape_html("it's"), "it&#39;s");
}

#[test]
fn truncate_chars_marks_only_a_real_cut_and_keeps_whole_characters() {
    assert_eq!(truncate_chars("abcdef", 3), "abc\u{2026}");
    assert_eq!(truncate_chars("abc", 3), "abc");
    assert_eq!(truncate_chars("h\u{e9}llo", 2), "h\u{e9}\u{2026}");
    assert_eq!(truncate_chars("", 0), "");
}
