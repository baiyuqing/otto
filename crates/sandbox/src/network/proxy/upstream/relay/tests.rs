use super::*;

#[tokio::test]
async fn delegates_name_and_preserves_application_bytes() {
    let (mut client, mut server) = tokio::io::duplex(128);
    server
        .write_all(&[5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0, 42])
        .await
        .unwrap();
    server.shutdown().await.unwrap();
    handshake(&mut client, "a.example").await.unwrap();
    assert_eq!(client.read_u8().await.unwrap(), 42);
    drop(client);
    let mut request = Vec::new();
    server.read_to_end(&mut request).await.unwrap();
    assert_eq!(
        request,
        b"\x05\x01\x00\x05\x01\x00\x03\x09a.example\x01\xbb"
    );
}

#[tokio::test]
async fn rejects_auth_failure_refusal_and_incomplete_replies() {
    for reply in [
        &[5, 2][..],
        &[5, 0, 5, 2, 0, 1],
        &[5, 0, 5, 0, 0, 4, 0],
        &[5, 0, 5, 0, 0, 3, 0],
        &[5, 0, 5, 0, 0, 7],
    ] {
        let (mut client, mut server) = tokio::io::duplex(128);
        server.write_all(reply).await.unwrap();
        server.shutdown().await.unwrap();
        assert!(handshake(&mut client, "a.example").await.is_err());
    }
}
