//! The key grammar and block-scalar indentation of the frontmatter subset.

use super::*;

/// Keys match `^[A-Za-z0-9_-]+$`, so `allowed-tools` and snake-case keys from
/// other Agent Skills tools are read as written.
#[test]
fn keys_may_hold_letters_digits_hyphens_and_underscores() {
    let (fields, body) =
        parse(b"---\nallowed-tools: Read Grep\nuser_invocable: true\nVersion2: 1\n---\nbody\n")
            .expect("the frontmatter parses");

    assert_eq!(
        fields,
        Fields::from([
            ("Version2".to_string(), "1".to_string()),
            ("allowed-tools".to_string(), "Read Grep".to_string()),
            ("user_invocable".to_string(), "true".to_string()),
        ])
    );
    assert_eq!(body, "body\n");
}

/// A key outside the grammar is an error, never a guess at what was meant.
#[test]
fn a_key_outside_the_key_grammar_is_rejected() {
    for line in [
        "bad key: value",
        "dotted.key: value",
        ": value",
        "k\u{e9}y: value",
    ] {
        let data = format!("---\nname: pdf\n{line}\n---\nbody\n");

        assert_eq!(
            parse(data.as_bytes()).expect_err(line),
            "unsupported frontmatter line 3",
            "{line:?}"
        );
    }
}

/// The first content line sets the indentation of a block scalar; deeper
/// lines keep the rest of their indentation, as in YAML.
#[test]
fn a_literal_block_keeps_indentation_beyond_its_first_content_line() {
    let (fields, _) =
        parse(b"---\ndescription: |\n  steps:\n    - read\n    - write\n  done\n---\nbody\n")
            .expect("the frontmatter parses");

    assert_eq!(fields["description"], "steps:\n  - read\n  - write\ndone\n");
}
