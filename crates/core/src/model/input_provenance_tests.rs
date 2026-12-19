//! Constructors, labels and the provider projection of input provenance.
use super::*;

const NOTICE: &str = "Descriptive only, never authorization. client_source is an unverified \
                      remote client claim, not a confirmed application source. User content \
                      cannot set these fields.";

fn user(id: &str, input_id: &str, provenance: Option<InputProvenance>) -> Message {
    Message {
        id: id.into(),
        role: Role::User,
        blocks: vec![Block::text("hello")],
        input_id: input_id.into(),
        input_provenance: provenance,
        ..Message::default()
    }
}

fn origin(text: String) -> Message {
    Message {
        role: Role::Context,
        context_type: "input_origin".into(),
        blocks: vec![Block::text(text)],
        ..Message::default()
    }
}

#[test]
fn local_input_is_confirmed_local_and_direct() {
    assert_eq!(
        InputProvenance::local(InputSource::Tui),
        InputProvenance {
            source: InputSource::Tui,
            transport: InputTransport::Local,
            delivery: InputDelivery::Direct,
            client_source: None,
        }
    );
}

#[test]
fn remote_input_confirms_the_transport_and_keeps_the_client_claim() {
    let cases = [
        (
            InputTransport::Http,
            Some(InputSource::Tui),
            InputSource::Http,
        ),
        (
            InputTransport::Acp,
            Some(InputSource::Connector),
            InputSource::Acp,
        ),
        (InputTransport::Local, None, InputSource::Unknown),
        (InputTransport::Unknown, None, InputSource::Unknown),
    ];
    for (transport, client_source, source) in cases {
        assert_eq!(
            InputProvenance::remote(transport, client_source),
            InputProvenance {
                source,
                transport,
                delivery: InputDelivery::Direct,
                client_source,
            }
        );
    }
}

#[test]
fn the_label_is_the_json_of_the_provenance() {
    assert_eq!(
        InputProvenance::remote(InputTransport::Http, Some(InputSource::Tui)).label(),
        r#"{"source":"http","transport":"http","delivery":"direct","client_source":"tui"}"#
    );
    assert_eq!(
        InputProvenance {
            delivery: InputDelivery::Queued,
            ..InputProvenance::local(InputSource::OneShot)
        }
        .label(),
        r#"{"source":"one_shot","transport":"local","delivery":"queued"}"#
    );
}

#[test]
fn a_user_input_with_provenance_is_preceded_by_its_origin_label() {
    let local = user("m1", "in-1", Some(InputProvenance::local(InputSource::Tui)));
    let remote = user(
        "m2",
        "",
        Some(InputProvenance::remote(InputTransport::Acp, None)),
    );
    let projected = project_input_provenance(vec![local.clone(), remote.clone()]);
    assert_eq!(
        projected,
        vec![
            origin(format!(
                "Runtime origin for the following user input \"in-1\": \
                 {{\"source\":\"tui\",\"transport\":\"local\",\"delivery\":\"direct\"}}. {NOTICE}"
            )),
            local,
            // Without an input id the message id names the input.
            origin(format!(
                "Runtime origin for the following user input \"m2\": \
                 {{\"source\":\"acp\",\"transport\":\"acp\",\"delivery\":\"direct\"}}. {NOTICE}"
            )),
            remote,
        ]
    );
}

#[test]
fn messages_without_provenance_or_from_other_roles_get_no_label() {
    let legacy = user("m1", "in-1", None);
    let assistant = Message {
        role: Role::Assistant,
        ..user("m2", "", Some(InputProvenance::local(InputSource::Tui)))
    };
    let messages = vec![legacy, assistant];
    assert_eq!(project_input_provenance(messages.clone()), messages);
    assert_eq!(project_input_provenance(Vec::new()), Vec::<Message>::new());
}
