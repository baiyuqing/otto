use super::*;
use otto_core::model::Block;

fn image_remote(status: u16) -> Remote {
    let router = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
        assert_eq!(uri.path(), "/v1/sessions/s1/image-turns");
        let mut response = axum::response::Response::builder().status(status);
        if status == 200 {
            response = response
                .header("otto-turn-id", "t1")
                .header("content-type", "text/event-stream");
        }
        response.body(axum::body::Body::empty()).unwrap()
    });
    let remote = Remote::new(Client::in_process(router), "/work");
    remote.state().session = "s1".into();
    remote
}

fn send(ui: &mut Ui<'_>) {
    ui.app.composer.set_input("look");
    ui.app.draft_images.push(Block::image("/9j/", "image/jpeg"));
    ui.app.queue_action(Action::ImagePrompt);
    ui.app.queue_action(Action::ImagePrompt);
    assert!(!ui.run_actions());
    assert!(ui.app.next_action().is_none());
    assert!(ui.app.busy());
    assert_eq!(ui.app.draft_images.len(), 1);
}

#[tokio::test]
async fn image_acceptance_clears_only_the_unchanged_draft_and_follows_once() {
    for edit in [None, Some("text"), Some("image")] {
        let remote = image_remote(200);
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        send(&mut ui);
        match edit {
            Some("text") => ui.app.composer.set_input("new"),
            Some(_) => ui.app.draft_images.push(Block::image("/9j/", "image/jpeg")),
            None => {}
        }
        ui.drain_transport().await;
        assert_eq!(ui.followed.as_ref().unwrap().stream.turn_id, "t1");
        assert_eq!(remote.state().own, ["t1"]);
        let text = ui.app.composer.input.iter().collect::<String>();
        let count = ui.app.draft_images.len();
        match edit {
            Some("text") => assert_eq!((text.as_str(), count), ("new", 1)),
            Some(_) => assert_eq!((text.as_str(), count), ("look", 2)),
            None => assert_eq!((text.as_str(), count), ("", 0)),
        }
    }
}

#[tokio::test]
async fn image_rejection_or_missing_turn_id_keeps_draft_without_replay() {
    for status in [400, 404, 409, 204] {
        let remote = image_remote(status);
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        send(&mut ui);
        ui.drain_transport().await;
        assert!(!ui.app.busy());
        assert!(ui.transport.is_idle());
        assert!(ui.followed.is_none());
        assert_eq!(ui.app.composer.input.iter().collect::<String>(), "look");
        assert_eq!(ui.app.draft_images.len(), 1);
        assert_eq!(ui.connection.is_connected(), status != 204);
    }
}

#[test]
fn attachment_reads_respect_client_denylist() {
    let mut remote = image_remote(200);
    remote.image_denylist = Some(ReadDenylist::new("/home/example", vec!["~/private".into()]));
    assert!(!remote.can_read_image_attachment(Path::new("/home/example/private/image.png")));
    assert!(remote.can_read_image_attachment(Path::new("/home/example/public/image.png")));
    assert!(!remote.can_read_image_attachment(Path::new("image.png")));
}
