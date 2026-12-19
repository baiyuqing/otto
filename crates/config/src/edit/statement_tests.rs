//! Tests of key quoting in written headers and key paths, quoted statement
//! keys, value spans and implicit parent removal.

use super::*;

fn one_pair(key: &str, value: &str) -> toml::Table {
    let mut table = toml::Table::new();
    table.insert(key.into(), value.into());
    table
}

#[test]
fn written_header_and_key_path_quote_exactly_the_parts_that_are_not_bare_keys() {
    let updated = set_inline_table(
        "",
        &["h", "my-server", "my_server", "a b", "x9"],
        &["k-1", "k_2", "k 3", "last"],
        Some(one_pair("v", "1")),
    )
    .expect("append");
    assert_eq!(
        updated,
        "[h.my-server.my_server.\"a b\".x9]\nk-1.k_2.\"k 3\".\"last\" = { v = \"1\" }\n"
    );
    assert_eq!(
        set_inline_table("", &["h", ""], &["", "last"], Some(one_pair("v", "1"))).expect("append"),
        "[h.\"\"]\n\"\".\"last\" = { v = \"1\" }\n"
    );
}

#[test]
fn statement_keys_with_quoted_equals_signs_and_escapes_are_matched() {
    // The statement `<key>.d = 1` keeps the parent table non-empty after the removal.
    for (key_text, key) in [
        ("\"a=b\"", "a=b"),
        ("'a=b'", "a=b"),
        ("\"a\\\"=b\"", "a\"=b"),
    ] {
        let text = format!("[h]\n{key_text}.c = {{ x = \"1\" }}\n{key_text}.d = 1\n");
        assert_eq!(
            set_inline_table(&text, &["h"], &[key, "c"], None).expect(&text),
            format!("[h]\n{key_text}.d = 1\n"),
            "{text}"
        );
    }
}

#[test]
fn set_value_keeps_the_whitespace_between_the_equals_sign_and_the_value() {
    assert_eq!(
        set_value("[a]\nx =  1 # note\n", &["a"], "x", Some("2")).expect("set"),
        "[a]\nx =  2 # note\n"
    );
}

#[test]
fn remove_table_removes_an_implicit_parent_only_when_it_becomes_empty() {
    assert_eq!(
        remove_table("[m.s.one]\nx = 1\n[m.s.two]\ny = 2\n", &["m", "s", "one"]).expect("remove"),
        "[m.s.two]\ny = 2\n"
    );
    assert_eq!(
        remove_table("[a]\n[a.b]\nx = 1\n", &["a", "b"]).expect("remove"),
        "[a]\n"
    );
}

#[test]
fn removing_the_only_dotted_model_key_also_removes_its_emptied_parent() {
    let text = "[p]\nmodels.\"m\" = {}\n";
    let updated = set_inline_table(text, &["p"], &["models", "m"], None).expect("remove");
    assert_eq!(updated, "[p]\n");
}

#[test]
fn removing_one_of_two_dotted_model_keys_keeps_the_parent() {
    let text = "[p]\nmodels.\"m\" = {}\nmodels.\"n\" = { thinking = \"high\" }\n";
    let updated = set_inline_table(text, &["p"], &["models", "m"], None).expect("remove");
    assert_eq!(updated, "[p]\nmodels.\"n\" = { thinking = \"high\" }\n");
}

#[test]
fn a_value_is_replaced_after_a_quoted_key_part_that_holds_an_equals_sign() {
    let text = "[h]\n\"a=b\".c = { x = \"1\" }\n";
    let updated =
        set_inline_table(text, &["h"], &["a=b", "c"], Some(one_pair("y", "2"))).expect("replace");
    assert_eq!(updated, "[h]\n\"a=b\".c = { y = \"2\" }\n");
}
