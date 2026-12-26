use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{AddressType, DNS_JSON, MAX_ANSWERS, MAX_BODY, check_response, parse, request};

#[test]
fn refuses_non_ok_status_ambiguous_media_type_and_oversized_content_length() {
    let mut headers = HeaderMap::new();
    assert!(check_response(StatusCode::OK, &headers, None).is_err());
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/dns-json; charset=utf-8"),
    );
    assert!(check_response(StatusCode::OK, &headers, None).is_ok());
    assert!(check_response(StatusCode::OK, &headers, Some(MAX_BODY as u64)).is_ok());
    assert!(check_response(StatusCode::OK, &headers, Some(MAX_BODY as u64 + 1)).is_err());
    for status in [
        StatusCode::PARTIAL_CONTENT,
        StatusCode::FOUND,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        assert!(check_response(status, &headers, None).is_err());
    }
    headers.append(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    assert!(check_response(StatusCode::OK, &headers, None).is_err());
}

const HOST: &str = "www.example.test";

fn message(kind: AddressType, answers: Vec<Value>) -> Value {
    json!({
        "Status": 0,
        "TC": false,
        "Question": [{"name": "WWW.example.test.", "type": kind.code()}],
        "Answer": answers,
    })
}

fn answer(name: &str, kind: u16, data: &str) -> Value {
    json!({"name": name, "type": kind, "TTL": 60, "data": data})
}

fn addresses(reply: Value, kind: AddressType) -> Result<Vec<std::net::IpAddr>, ()> {
    parse(&serde_json::to_vec(&reply).unwrap(), HOST, kind)
}

#[test]
fn requests_use_https_dns_json_and_only_name_and_type() {
    let client = otto_http_transport::tls_provider::http_client_builder()
        .no_proxy()
        .build()
        .unwrap();
    let endpoint = "https://resolver.example.test/dns-query".parse().unwrap();
    for (kind, qtype) in [(AddressType::A, "A"), (AddressType::Aaaa, "AAAA")] {
        let request = request(&client, &endpoint, HOST, kind).build().unwrap();
        assert_eq!(request.method(), Method::GET);
        assert_eq!(request.url().scheme(), "https");
        assert_eq!(request.url().host_str(), Some("resolver.example.test"));
        assert_eq!(request.url().path(), "/dns-query");
        assert_eq!(
            request
                .url()
                .query_pairs()
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect::<Vec<_>>(),
            [
                ("name".to_owned(), HOST.to_owned()),
                ("type".to_owned(), qtype.to_owned())
            ]
        );
        assert_eq!(request.headers().len(), 1);
        assert_eq!(request.headers()[reqwest::header::ACCEPT], DNS_JSON);
        assert!(request.url().username().is_empty());
        assert!(request.url().password().is_none());
        assert!(request.body().is_none());
    }
}

#[test]
fn accepts_public_addresses_at_the_end_of_an_unordered_cname_chain() {
    let kind = AddressType::A;
    let reply = message(
        kind,
        vec![
            answer("terminal.example.test.", 1, "93.184.216.34"),
            answer("middle.example.test.", 5, "Terminal.example.test."),
            answer(HOST, 5, "Middle.example.test."),
            answer("terminal.example.test", 1, "93.184.216.34"),
        ],
    );
    assert_eq!(
        addresses(reply, kind).unwrap(),
        ["93.184.216.34".parse::<std::net::IpAddr>().unwrap()]
    );
    let kind = AddressType::Aaaa;
    let reply = message(kind, vec![answer(HOST, 28, "2606:4700::1111")]);
    assert_eq!(
        addresses(reply, kind).unwrap(),
        ["2606:4700::1111".parse::<std::net::IpAddr>().unwrap()]
    );
}

#[test]
fn allows_nodata_but_never_uses_additional_records() {
    let kind = AddressType::Aaaa;
    let mut reply = message(kind, vec![answer(HOST, 5, "alias.example.test")]);
    reply["Additional"] = json!([answer("alias.example.test", 28, "2606:4700::1111")]);
    assert!(addresses(reply, kind).unwrap().is_empty());

    let mut reply = message(kind, vec![]);
    reply.as_object_mut().unwrap().remove("Answer");
    assert!(addresses(reply, kind).unwrap().is_empty());
}

#[test]
fn refuses_invalid_status_truncation_and_mismatched_questions() {
    let kind = AddressType::A;
    for (field, data) in [
        ("Status", json!(2)),
        ("Status", json!(3)),
        ("TC", json!(true)),
        ("TC", Value::Null),
        ("Answer", Value::Null),
        ("Question", json!([])),
        (
            "Question",
            json!([{"name": "other.example.test", "type": 1}]),
        ),
        ("Question", json!([{"name": HOST, "type": 28}])),
        (
            "Question",
            json!([{"name": HOST, "type": 1}, {"name": HOST, "type": 1}]),
        ),
    ] {
        let mut reply = message(kind, vec![answer(HOST, 1, "93.184.216.34")]);
        reply[field] = data;
        assert!(addresses(reply, kind).is_err(), "accepted invalid {field}");
    }
    assert!(parse(br#"{"Status":0,"TC":false,"Question": ["#, HOST, kind).is_err());
    assert!(parse(&vec![b' '; MAX_BODY + 1], HOST, kind).is_err());
    let records = vec![answer(HOST, 1, "93.184.216.34"); MAX_ANSWERS + 1];
    assert!(addresses(message(kind, records), kind).is_err());
}

#[test]
fn refuses_unsafe_or_malformed_address_records() {
    let kind = AddressType::A;
    for data in [
        "10.0.0.1",
        "169.254.169.254",
        "198.18.1.5",
        "2606:4700::1111",
        "93.184.216.34:443",
        "93.184.216.34 1.1.1.1",
    ] {
        let reply = message(
            kind,
            vec![answer(HOST, 1, "93.184.216.34"), answer(HOST, 1, data)],
        );
        assert!(addresses(reply, kind).is_err(), "accepted {data}");
    }
    let kind = AddressType::Aaaa;
    for data in ["1.1.1.1", "::1", "::ffff:127.0.0.1", "fe80::1%en0"] {
        let reply = message(kind, vec![answer(HOST, 28, data)]);
        assert!(addresses(reply, kind).is_err(), "accepted {data}");
    }
}

#[test]
fn refuses_unrelated_records_and_invalid_cname_chains() {
    let kind = AddressType::A;
    let alias = "alias.example.test";
    for records in [
        vec![answer(alias, 1, "93.184.216.34")],
        vec![answer(HOST, 5, alias), answer(alias, 5, HOST)],
        vec![answer(HOST, 5, alias), answer(HOST, 1, "93.184.216.34")],
        vec![
            answer(HOST, 5, alias),
            answer(HOST, 5, "other.example.test"),
        ],
        vec![answer(HOST, 5, "alias.example.test..")],
        vec![answer(HOST, 28, "2606:4700::1111")],
        vec![answer(HOST, 16, "93.184.216.34")],
    ] {
        assert!(addresses(message(kind, records), kind).is_err());
    }
}
