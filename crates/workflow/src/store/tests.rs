use super::*;

#[test]
fn errors_display_their_kind_and_reason() {
    assert_eq!(Error::NotFound.to_string(), "workflow run not found");
    assert_eq!(
        Error::Conflict("the run is at revision 3, not 2".into()).to_string(),
        "conflict: the run is at revision 3, not 2"
    );
    assert_eq!(
        Error::Owned.to_string(),
        "the run is driven by another live Otto process"
    );
    assert_eq!(
        Error::Storage("disk I/O error".into()).to_string(),
        "workflow store error: disk I/O error"
    );
}
