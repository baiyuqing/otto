//! Exact bounds of the catalog response reader and the row validation counts.

use super::*;
use otto_faults::http as fixture;

/// A 200 response whose body is `body`, framed by `Content-Length` when
/// `declare` is true and by connection close otherwise.
fn response(body: &[u8], declare: bool) -> Vec<u8> {
    let mut out = String::from("HTTP/1.1 200 OK\r\nConnection: close\r\n");
    if declare {
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

#[tokio::test]
async fn a_body_of_exactly_the_size_limit_is_read_whole() {
    for declare in [true, false] {
        let origin = fixture::spawn(move |_| response(&vec![b'a'; MAX_BODY], declare)).await;
        let bytes = read(http().unwrap().get(&origin.url)).await.unwrap();
        assert_eq!(bytes.len(), MAX_BODY, "declare = {declare}");
        assert!(bytes.iter().all(|&b| b == b'a'));
    }
}

#[tokio::test]
async fn an_undeclared_body_one_byte_over_the_limit_is_rejected() {
    let origin = fixture::spawn(|_| response(&vec![b'a'; MAX_BODY + 1], false)).await;
    let error = read(http().unwrap().get(&origin.url)).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "model catalog exceeds response size limit"
    );
}

fn ids(catalog: &ModelCatalog) -> Vec<&str> {
    catalog.models.iter().map(|m| m.id.as_str()).collect()
}

#[test]
fn a_row_without_an_id_is_counted_as_omitted() {
    let c = parse(br#"{"data":[{"name":"no-id"},{"id":"kept"}]}"#, false).unwrap();
    assert_eq!(ids(&c), ["kept"]);
    assert_eq!(c.omitted, 1);
    let c = parse(br#"{"models":[{"id":"not-a-slug"},{"slug":"kept"}]}"#, true).unwrap();
    assert_eq!(ids(&c), ["kept"]);
    assert_eq!(c.omitted, 1);
}

#[test]
fn ids_must_be_non_empty_bounded_and_free_of_whitespace_and_control_characters() {
    let longest = "a".repeat(MAX_ID);
    let too_long = "b".repeat(MAX_ID + 1);
    let body = serde_json::json!({"data": [
        {"id": ""},
        {"id": too_long},
        {"id": longest},
        {"id": "space id"},
        {"id": "bell\u{7}id"},
        {"id": "plain"},
    ]});
    let c = parse(&serde_json::to_vec(&body).unwrap(), false).unwrap();
    assert_eq!(ids(&c), [longest.as_str(), "plain"]);
    assert_eq!(c.omitted, 4);
}

#[test]
fn oversized_metadata_is_dropped_and_counted_while_the_model_is_kept() {
    let description = "d".repeat(MAX_METADATA);
    let body = serde_json::json!({"data": [{
        "id": "model",
        "description": description,
        "display_name": "Model",
    }]});
    let c = parse(&serde_json::to_vec(&body).unwrap(), false).unwrap();
    assert_eq!(ids(&c), ["model"]);
    // The serialized description is MAX_METADATA + 2 bytes (the quotes).
    let mut want = Map::new();
    want.insert("display_name".into(), Value::from("Model"));
    assert_eq!(c.models[0].metadata, want);
    assert_eq!(c.omitted, 1);
}
