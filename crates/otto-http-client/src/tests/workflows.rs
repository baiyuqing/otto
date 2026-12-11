use super::*;

#[tokio::test]
async fn workflow_definitions_route_and_decode() {
    let (client, seen, _dir) = stub(|_, _| {
        json_body(
            StatusCode::OK,
            r#"{"definitions":[{"name":"review","description":"Check changes"}],"diagnostic_count":1}"#,
        )
    });
    let result = client.workflow_definitions("s1").await.unwrap();
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/sessions/s1/workflow-definitions"
    );
    assert_eq!(result.definitions[0].name, "review");
    assert_eq!(result.definitions[0].description, "Check changes");
    assert_eq!(result.diagnostic_count, 1);
}

#[tokio::test]
async fn workflow_definitions_empty() {
    let (client, _, _dir) =
        stub(|_, _| json_body(StatusCode::OK, r#"{"definitions":[],"diagnostic_count":0}"#));
    assert!(
        client
            .workflow_definitions("s1")
            .await
            .unwrap()
            .definitions
            .is_empty()
    );
}
