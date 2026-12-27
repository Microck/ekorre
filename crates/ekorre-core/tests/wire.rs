//! Every message on the IPC socket and on native messaging, as JSON text and as frames.

use std::{collections::BTreeSet, fmt::Debug, io::Cursor};

use ekorre_core::{
    FrameError, ProviderTemplate, ipc,
    ipc::{ClientMessage, ServerMessage},
    nmh,
    nmh::{ExtensionMessage, HostMessage},
    protection, provider_presets,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const CONTRACT: &str = include_str!("../../../docs/ARCHITECTURE.md");

fn fixture(text: &str, list: &str) -> Vec<Value> {
    let mut file: Value = serde_json::from_str(text).unwrap();
    serde_json::from_value(file[list].take()).unwrap()
}

fn ipc_fixture(list: &str) -> Vec<Value> {
    fixture(include_str!("../../../fixtures/ipc-messages.json"), list)
}

fn native_fixture(list: &str) -> Vec<Value> {
    fixture(include_str!("../../../fixtures/native-messages.json"), list)
}

/// Asserts that each message parses as `T` and serializes back to the same JSON.
fn assert_round_trip<T: Serialize + DeserializeOwned + Debug>(messages: &[Value]) {
    assert!(!messages.is_empty());
    for message in messages {
        let parsed: T = serde_json::from_value(message.clone())
            .unwrap_or_else(|error| panic!("{error}: {message}"));
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), message);
    }
}

/// The JSON examples in the contract that are marked `<!-- wire: name -->`, one for each line.
fn contract_examples(name: &str) -> Vec<Value> {
    let marker = format!("<!-- wire: {name} -->\n```json\n");
    let (_, rest) = CONTRACT
        .split_once(&marker)
        .expect("the contract has this example");
    let (block, _) = rest.split_once("```").unwrap();
    block
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn values_at(messages: &[Value], pointer: &str) -> BTreeSet<String> {
    messages
        .iter()
        .filter_map(|message| message.pointer(pointer)?.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn the_examples_in_the_contract_round_trip() {
    assert_round_trip::<ClientMessage>(&contract_examples("ClientMessage"));
    assert_round_trip::<ServerMessage>(&contract_examples("ServerMessage"));
    assert_round_trip::<ExtensionMessage>(&contract_examples("ExtensionMessage"));
    assert_round_trip::<HostMessage>(&contract_examples("HostMessage"));
}

#[test]
fn the_shipped_presets_are_the_ones_in_the_contract() {
    let (_, rest) = CONTRACT
        .split_once("<!-- wire: Vec<ProviderTemplate> -->\n```json\n")
        .unwrap();
    let (block, _) = rest.split_once("```").unwrap();
    let documented: Vec<ProviderTemplate> = serde_json::from_str(block).unwrap();
    assert_eq!(provider_presets(), documented);
}

#[test]
fn every_message_between_clients_and_the_daemon_round_trips() {
    let (client, server) = (ipc_fixture("client"), ipc_fixture("server"));
    assert_round_trip::<ClientMessage>(&client);
    assert_round_trip::<ServerMessage>(&server);
    // One for each variant, so that a new variant without a fixture fails here.
    assert_eq!(values_at(&client, "/request/type").len(), 25, "requests");
    assert_eq!(
        values_at(&server, "/outcome/ok/type").len(),
        15,
        "responses"
    );
    assert_eq!(
        values_at(&server, "/outcome/error/code").len(),
        9,
        "error codes"
    );
    assert_eq!(values_at(&server, "/event/type").len(), 8, "events");
    assert_eq!(
        values_at(&server, "/event/status/state/phase").len(),
        6,
        "states"
    );
    assert_eq!(
        values_at(&server, "/event/status/state/reason/type").len(),
        8,
        "reasons"
    );
    assert_eq!(
        values_at(&server, "/event/status/state/reason/failure/type").len(),
        10,
        "failures"
    );
}

#[test]
fn the_protection_in_each_status_fixture_is_the_derived_one() {
    for message in ipc_fixture("server") {
        let message: ServerMessage = serde_json::from_value(message).unwrap();
        if let ServerMessage::Event {
            event: ipc::Event::StatusChanged { status },
        } = message
        {
            assert_eq!(ipc::Status::new(status.state.clone()), status);
            assert_eq!(protection(&status.state), status.protection);
        }
    }
}

#[test]
fn every_message_of_the_extension_round_trips() {
    let (extension, host) = (native_fixture("extension"), native_fixture("host"));
    assert_round_trip::<ExtensionMessage>(&extension);
    assert_round_trip::<HostMessage>(&host);
    assert_eq!(values_at(&extension, "/request/type").len(), 4, "requests");
    assert_eq!(values_at(&host, "/outcome/ok/type").len(), 4, "responses");
    assert_eq!(values_at(&host, "/event/type").len(), 3, "events");
}

#[test]
fn the_host_refuses_unknown_requests_and_any_extra_field() {
    for message in native_fixture("refused_by_host") {
        assert!(
            serde_json::from_value::<ExtensionMessage>(message.clone()).is_err(),
            "{message}"
        );
    }
}

/// `NewAccount` flattens an `AccountSpec`, and serde alone does not promise this for such a type.
#[test]
fn a_new_account_refuses_unknown_missing_and_repeated_fields() {
    let message = ipc_fixture("client")
        .into_iter()
        .find(|message| message["request"]["type"] == "add_account")
        .unwrap();
    let parses = |text: &str| serde_json::from_str::<ClientMessage>(text).is_ok();
    assert!(parses(&message.to_string()));

    for pointer in ["/request/account", "/request/account/template"] {
        let mut message = message.clone();
        message.pointer_mut(pointer).unwrap()["id_token"] = json!("s3cret");
        assert!(!parses(&message.to_string()), "{pointer}");
    }
    for field in [
        "template",
        "scheme",
        "username",
        "password",
        "countries",
        "session",
    ] {
        let mut message = message.clone();
        let account = message["request"]["account"].as_object_mut().unwrap();
        account.remove(field).unwrap();
        assert!(!parses(&message.to_string()), "{field}");
    }
    let repeated = message
        .to_string()
        .replace("\"port\":9000", "\"port\":9000,\"port\":9001");
    assert!(repeated.contains("9001") && !parses(&repeated));
}

#[test]
fn debug_output_of_messages_hides_passwords() {
    for (message, secret) in [
        (
            json!({"id": 1, "request": {"type": "import", "text": "h:1:u:s3cret", "default_scheme": "http", "country": null, "dry_run": true}}),
            "s3cret",
        ),
        (
            ipc_fixture("client")
                .into_iter()
                .find(|m| m["request"]["type"] == "add_account")
                .unwrap(),
            "hunter2",
        ),
    ] {
        assert!(message.to_string().contains(secret));
        let parsed: ClientMessage = serde_json::from_value(message).unwrap();
        assert!(!format!("{parsed:?}").contains(secret), "{parsed:?}");
    }
}

#[test]
fn a_line_is_one_message_even_when_a_string_holds_a_newline() {
    let message: ClientMessage = serde_json::from_value(ipc_fixture("client")[9].clone()).unwrap();
    assert!(format!("{:?}", message.request).starts_with("Import"));
    let line = ipc::encode_line(&message).unwrap();
    assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(line.last(), Some(&b'\n'));
    assert_eq!(ipc::decode_line::<ClientMessage>(&line).unwrap(), message);
}

#[test]
fn lines_are_read_in_order_until_the_end() {
    let messages: Vec<ClientMessage> =
        serde_json::from_value(Value::Array(ipc_fixture("client"))).unwrap();
    let mut stream = Cursor::new(
        messages
            .iter()
            .flat_map(|message| ipc::encode_line(message).unwrap())
            .collect::<Vec<u8>>(),
    );
    for message in &messages {
        assert_eq!(
            ipc::read_line::<ClientMessage>(&mut stream)
                .unwrap()
                .as_ref(),
            Some(message)
        );
    }
    assert!(
        ipc::read_line::<ClientMessage>(&mut stream)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_line_above_one_mebibyte_is_refused_in_both_directions() {
    // `"` + text + `"` + newline.
    let longest = "x".repeat(ipc::MAX_MESSAGE_BYTES - 3);
    let line = ipc::encode_line(&longest).unwrap();
    assert_eq!(line.len(), 1024 * 1024);
    assert_eq!(
        ipc::read_line::<String>(&mut Cursor::new(&line)).unwrap(),
        Some(longest.clone())
    );

    let too_long = longest + "x";
    assert!(matches!(
        ipc::encode_line(&too_long),
        Err(FrameError::TooLong)
    ));
    let line = [serde_json::to_vec(&too_long).unwrap(), b"\n".to_vec()].concat();
    assert!(matches!(
        ipc::decode_line::<String>(&line),
        Err(FrameError::TooLong)
    ));
    let read = ipc::read_line::<String>(&mut Cursor::new(&line));
    assert!(matches!(read, Err(FrameError::TooLong)));
}

#[test]
fn a_connection_that_ends_inside_a_message_is_an_error() {
    let read = ipc::read_line::<Value>(&mut Cursor::new(b"{\"id\":1"));
    assert!(matches!(read, Err(FrameError::Truncated)));
    for cut in [&[5, 0][..], &[5, 0, 0, 0, b'"', b'a']] {
        let read = nmh::read_message::<Value>(&mut Cursor::new(cut));
        assert!(matches!(read, Err(FrameError::Truncated)), "{read:?}");
    }
}

#[test]
fn a_bad_message_is_reported_without_quoting_it() {
    let line = b"{\"id\":1,\"request\":{\"type\":\"open_lease\",\"country\":\"s3cret\"}}\n";
    let error = ipc::decode_line::<ClientMessage>(line).unwrap_err();
    assert!(matches!(error, FrameError::Malformed(_)));
    assert!(!format!("{error} {error:?}").contains("s3cret"));
}

#[test]
fn native_messages_have_a_length_in_native_byte_order() {
    let mut stream = Vec::new();
    nmh::write_message(&mut stream, &json!({"id": 1})).unwrap();
    assert_eq!(stream, [&8_u32.to_ne_bytes()[..], b"{\"id\":1}"].concat());

    nmh::write_message(&mut stream, &json!("second")).unwrap();
    let mut stream = Cursor::new(stream);
    assert_eq!(
        nmh::read_message(&mut stream).unwrap(),
        Some(json!({"id": 1}))
    );
    assert_eq!(
        nmh::read_message(&mut stream).unwrap(),
        Some(json!("second"))
    );
    assert_eq!(nmh::read_message::<Value>(&mut stream).unwrap(), None);
}

#[test]
fn the_host_refuses_a_long_message_before_it_reads_it() {
    let frame = |text: &str| {
        let body = serde_json::to_vec(text).unwrap();
        [&(body.len() as u32).to_ne_bytes()[..], &body].concat()
    };
    let longest = "x".repeat(64 * 1024 - 2);
    let read = nmh::read_message(&mut Cursor::new(frame(&longest))).unwrap();
    assert_eq!(read, Some(longest.clone()));

    let mut stream = Cursor::new(frame(&(longest + "x")));
    assert!(matches!(
        nmh::read_message::<String>(&mut stream),
        Err(FrameError::TooLong)
    ));
    assert_eq!(stream.position(), 4);
}

#[test]
fn the_host_does_not_send_what_a_browser_would_reject() {
    let mut stream = Vec::new();
    let error = nmh::write_message(&mut stream, &"x".repeat(1_000_001)).unwrap_err();
    assert!(matches!(error, FrameError::TooLong));
    assert!(stream.is_empty());
}

#[test]
fn unit_ipc_requests_reject_unknown_fields() {
    for kind in [
        "subscribe",
        "get_status",
        "disconnect",
        "list_countries",
        "list_sources",
        "list_templates",
        "get_usage",
        "get_settings",
        "check_for_update",
        "prepare_update",
    ] {
        let ok = format!(r#"{{"id":1,"request":{{"type":"{kind}"}}}}"#);
        assert!(
            ipc::decode_line::<ClientMessage>(ok.as_bytes()).is_ok(),
            "{kind}"
        );
        let bad = format!(r#"{{"id":1,"request":{{"type":"{kind}","extra":"s3cret"}}}}"#);
        let err = ipc::decode_line::<ClientMessage>(bad.as_bytes()).unwrap_err();
        assert!(matches!(err, FrameError::Malformed(_)), "{kind}: {err:?}");
    }
}
