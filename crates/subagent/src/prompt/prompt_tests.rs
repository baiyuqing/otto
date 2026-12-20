//! The listing budget at its exact boundary and the warning texts of each
//! degradation level.

use super::*;

/// The bytes the entries may use: the cap minus the fixed header and footer.
fn entry_budget() -> usize {
    MAX_LISTING_BYTES - AGENTS_HEADER.len() - AGENTS_FOOTER.len()
}

fn definition(name: &str, description: &str) -> Definition {
    Definition {
        name: name.to_string(),
        description: description.to_string(),
        context: "fresh".to_string(),
        ..Definition::default()
    }
}

/// The length of a full entry, `<agent name="N">D</agent>\n`.
fn full_entry_len(name: &str, description: &str) -> usize {
    "<agent name=\"\">".len() + name.len() + description.len() + "</agent>\n".len()
}

/// Eight definitions whose full entries add up to exactly `total` bytes.
fn definitions_totalling(total: usize) -> Vec<Definition> {
    let names: Vec<String> = (0..8).map(|index| format!("agent-{index}")).collect();
    let fixed: usize = names.iter().map(|name| full_entry_len(name, "")).sum();
    let description_bytes = total - fixed;
    let base = description_bytes / 8;
    let mut definitions = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let length = if index == 7 {
            description_bytes - base * 7
        } else {
            base
        };
        assert!(
            length <= 1024,
            "a valid description holds at most 1024 characters"
        );
        definitions.push(definition(name, &"d".repeat(length)));
    }
    definitions
}

/// A listing whose full entries fill the budget exactly is complete and
/// raises no warning: the cap is the largest size that fits.
#[test]
fn full_entries_that_fill_the_budget_exactly_render_without_warning() {
    let definitions = definitions_totalling(entry_budget());
    let expected_body: String = definitions
        .iter()
        .map(|definition| render_entry(definition, Detail::Full))
        .collect();
    assert_eq!(expected_body.len(), entry_budget());
    let catalog = Catalog::from_definitions(definitions);

    let (section, warnings) = prompt_section(&catalog);

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(section.len(), MAX_LISTING_BYTES);
    assert_eq!(
        section,
        format!("{AGENTS_HEADER}{expected_body}{AGENTS_FOOTER}")
    );
}

#[test]
fn one_byte_over_the_budget_falls_back_to_truncated_descriptions() {
    let catalog = Catalog::from_definitions(definitions_totalling(entry_budget() + 1));

    let (section, warnings) = prompt_section(&catalog);

    assert_eq!(
        warnings,
        ["agents listing exceeds 8192 bytes; shortened to names and truncated descriptions"]
    );
    let first = format!("<agent name=\"agent-0\">{}…</agent>\n", "d".repeat(120));
    assert!(section.contains(&first), "{section}");
}

/// Descriptions too long even after truncation fall back to names only.
#[test]
fn a_catalog_whose_short_descriptions_do_not_fit_lists_names_only() {
    let definitions: Vec<Definition> = (0..100)
        .map(|index| definition(&format!("agent-{index:03}"), &"d".repeat(1024)))
        .collect();
    let catalog = Catalog::from_definitions(definitions);

    let (section, warnings) = prompt_section(&catalog);

    assert_eq!(
        warnings,
        ["agents listing exceeds 8192 bytes; shortened to names only"]
    );
    assert!(
        section.contains("<agent name=\"agent-000\"></agent>\n"),
        "{section}"
    );
    assert!(
        section.contains("<agent name=\"agent-099\"></agent>\n"),
        "{section}"
    );
}

/// Names alone that exceed the budget keep every entry that fits, including
/// one that ends exactly at the budget, and the warning names the rest in
/// order.
#[test]
fn names_only_listing_keeps_an_entry_that_ends_exactly_at_the_budget() {
    let budget = entry_budget();
    // Each `agent-NNNN` entry is `<agent name="agent-NNNN"></agent>\n`.
    let entry_len = full_entry_len("agent-0000", "");
    let whole = budget / entry_len;
    let remainder = budget - whole * entry_len;
    // Replace the last whole entry with a longer name that absorbs the
    // remainder, so the kept entries end exactly at the budget.
    let filler_name_len = "agent-0000".len() + remainder;
    assert!(
        remainder > 0 && filler_name_len <= 64,
        "remainder = {remainder}"
    );
    let mut definitions: Vec<Definition> = (0..whole - 1)
        .map(|index| definition(&format!("agent-{index:04}"), ""))
        .collect();
    let filler = format!("agent-{}", "z".repeat(filler_name_len - "agent-".len()));
    definitions.push(definition(&filler, ""));
    let dropped = ["zz-dropped-a", "zz-dropped-b", "zz-dropped-c"];
    for name in dropped {
        definitions.push(definition(name, ""));
    }
    let kept_body: String = definitions[..whole]
        .iter()
        .map(|definition| render_entry(definition, Detail::NameOnly))
        .collect();
    assert_eq!(kept_body.len(), budget);
    let catalog = Catalog::from_definitions(definitions);

    let (section, warnings) = prompt_section(&catalog);

    assert_eq!(
        warnings,
        [format!(
            "agents listing exceeds 8192 bytes even with names only; dropped: {}",
            dropped.join(", ")
        )]
    );
    assert_eq!(
        section,
        format!("{AGENTS_HEADER}{kept_body}{AGENTS_FOOTER}")
    );
}
