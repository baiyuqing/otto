//! The `list_models` definition the model sees, and the byte bound of the
//! rendered catalog: complete ids only, explicit truncation and omission.

use super::*;
use otto_provider::catalog::{CatalogModel, ModelCatalog};

fn catalog(ids: &[&str], omitted: usize) -> ModelCatalog {
    ModelCatalog {
        models: ids
            .iter()
            .map(|id| CatalogModel {
                id: (*id).to_owned(),
                metadata: Default::default(),
            })
            .collect(),
        omitted,
    }
}

#[test]
fn list_models_definition_takes_no_arguments() {
    let expected = list_models_definition();
    assert_eq!(expected.name, "list_models");
    assert!(
        expected
            .description
            .starts_with("List this session's provider model catalog before choosing a model id"),
        "{}",
        expected.description
    );
    let schema: serde_json::Value =
        serde_json::from_str(expected.parameters.as_ref().expect("schema").get()).unwrap();
    assert_eq!(
        schema,
        json!({"type": "object", "additionalProperties": false, "properties": {}})
    );

    let tool = ListModelsTool::new(Arc::new(Client::new("not a url", "key")), 1024);
    let advertised = tool.definition();
    assert_eq!(advertised.name, expected.name);
    assert_eq!(advertised.description, expected.description);
    assert_eq!(
        advertised.parameters.as_ref().map(|raw| raw.get()),
        expected.parameters.as_ref().map(|raw| raw.get())
    );
}

#[test]
fn a_catalog_of_exactly_the_limit_is_shown_in_full() {
    assert_eq!(render(&catalog(&["model-a"], 0), 7), "model-a");
    assert_eq!(
        render(&catalog(&["model-a", "model-b"], 0), 15),
        "model-a\nmodel-b"
    );
}

#[test]
fn ids_dropped_by_validation_are_reported_even_when_every_id_fits() {
    assert_eq!(
        render(&catalog(&["model-a"], 2), 4096),
        concat!(
            "model-a\n",
            "[catalog truncated/filtered: 0 entries not shown; ",
            "2 entries or metadata omitted by validation]"
        )
    );
}

#[test]
fn a_limit_too_small_for_one_id_and_the_notice_prints_a_marker_or_nothing() {
    let long = catalog(&["a-model-id-longer-than-the-limit"], 0);
    assert_eq!(render(&long, 11), "[truncated]");
    assert_eq!(render(&long, 10), "");
}
