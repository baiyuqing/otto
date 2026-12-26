use sha2::{Digest, Sha256};

use super::{amend_network_destination, revert_sandbox_config};

const FILTERED_ASK: &str =
    "[sandbox]\nnetwork = 'filtered'\n[sandbox.network_policy]\nunknown_domain = 'ask'\n";

#[test]
fn checked_amendment_changes_only_the_exact_list_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let original = format!(
        "# keep\n{FILTERED_ASK}allowed_domains = ['example.test'] # keep\n\
        allowed_destinations  = ['api.test:80'] # keep\n\n[providers.demo]\ntype = 'claude'\n"
    );
    std::fs::write(&path, &original).unwrap();
    let approved = hex::encode(Sha256::digest(original.as_bytes()));
    let amendment =
        amend_network_destination(&path, "api.test:443", true, Some(&approved)).unwrap();
    let updated = original.replace("['api.test:80']", "[\"api.test:80\", \"api.test:443\"]");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), updated);
    amend_network_destination(&path, "api.test:443", true, None).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), updated);
    assert_eq!(
        amend_network_destination(&path, "api.test:80", false, Some(&approved)).unwrap_err(),
        "configuration changed after approval; request approval again"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), updated);
    revert_sandbox_config(&path, &amendment).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn adding_requires_filtered_ask_and_does_not_override_a_domain_deny() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for (text, destination, message) in [
        (
            "[sandbox]\nnetwork = 'allow'",
            "api.test:443",
            "requires filtered network",
        ),
        (
            "[sandbox]\nnetwork = 'filtered'",
            "api.test:443",
            "requires filtered network",
        ),
        (FILTERED_ASK, "Api.test:443", "invalid network destination"),
        (
            "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\nunknown_domain='ask'\ndenied_domains=['*.EXAMPLE.test', 'API.test']",
            "sub.example.test:443",
            "denied_domains",
        ),
        (
            "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\nunknown_domain='ask'\ndenied_domains=['*.EXAMPLE.test', 'API.test']",
            "api.test:443",
            "denied_domains",
        ),
        (
            "[sandbox]\nnetwork='filtered'\nnetwork_policy={unknown_domain='ask'}",
            "api.test:443",
            "table header",
        ),
        (
            "[sandbox]\nnetwork='filtered'\nnetwork_policy.unknown_domain='ask'",
            "api.test:443",
            "table header",
        ),
    ] {
        std::fs::write(&path, text).unwrap();
        let error = amend_network_destination(&path, destination, true, None).unwrap_err();
        assert!(error.contains(message), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
    let text = format!("{FILTERED_ASK}denied_domains=['*.Example.TEST']\n# preserve\n");
    std::fs::write(&path, &text).unwrap();
    amend_network_destination(&path, "example.test:443", true, None).unwrap();
    let updated = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        updated,
        text.replace(
            "# preserve",
            "allowed_destinations = [\"example.test:443\"]\n# preserve"
        )
    );
}

#[test]
fn removal_works_without_ask_even_for_a_denied_destination_and_removes_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let prefix =
        "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\ndenied_domains=['api.test']\n";
    let original =
        format!("{prefix}allowed_destinations=['api.test:443', 'api.test:80', 'api.test:443']\n");
    std::fs::write(&path, &original).unwrap();
    amend_network_destination(&path, "api.test:443", false, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{prefix}allowed_destinations=[\"api.test:80\"]\n")
    );
    amend_network_destination(&path, "api.test:80", false, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{prefix}allowed_destinations=[]\n")
    );
}
