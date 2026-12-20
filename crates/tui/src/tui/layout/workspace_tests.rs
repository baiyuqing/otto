//! Tests for the footer workspace field when the last path component names
//! no directory (`.`, or a path of separators only).

use super::footer_workspace;

#[test]
fn a_trailing_dot_component_keeps_the_whole_workspace_path() {
    assert_eq!(footer_workspace("/srv/project/."), "/srv/project/.");
    assert_eq!(footer_workspace("."), ".");
}

#[test]
fn a_path_of_separators_only_is_shown_as_given() {
    assert_eq!(footer_workspace("///"), "///");
}
