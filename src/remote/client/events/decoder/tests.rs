use super::*;
use serde_json::json;

fn decode(input: &str) -> Result<Vec<Event>, Error> {
    let mut decoder = Decoder::new("42");
    input
        .bytes()
        .filter_map(|byte| decoder.push(byte).transpose())
        .collect()
}

fn live() -> Value {
    json!({"host_epoch":"epoch1", "run_id":"run1", "session_id":"42", "id":"reply",
        "kind":"assistant", "text_preview":"中文\nreply", "content_truncated":false})
}

#[test]
fn bytewise_utf8_crlf_comments_and_multiline_json() {
    let payload = serde_json::to_string_pretty(&live()).unwrap();
    let input = format!(
        "\u{feff}: ping\r\nevent: refresh\r\nid: 7\r\ndata: epoch1\r\n\r\nevent: live\r\n{}\r\n",
        payload
            .lines()
            .map(|line| format!("data: {line}\r\n"))
            .collect::<String>()
    );
    let events = decode(&input).unwrap();
    assert!(
        matches!(&events[0], Event::Refresh { epoch, revision } if epoch == "epoch1" && revision == "7")
    );
    assert!(
        matches!(&events[1], Event::Live { epoch, run, item } if epoch == "epoch1" && run == "run1" && item["text_preview"] == "中文\nreply")
    );
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode("event: refresh\rid: 1\rdata: epoch1\r\r")
            .unwrap()
            .len(),
        1
    );
    assert!(
        decode("event: refresh\ndata: incomplete")
            .unwrap()
            .is_empty()
    );
    assert!(
        decode("event: future\ndata: ignored\n\n: heartbeat\n\n")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejects_unbound_cross_session_invalid_and_oversized_events() {
    let prefix = "event: refresh\nid: 1\ndata: epoch1\n\n";
    assert!(decode(&format!("event: live\ndata: {}\n\n", live())).is_err());
    for (field, value) in [
        ("session_id", json!("99")),
        ("host_epoch", json!("epoch2")),
        ("kind", json!("user")),
        ("run_id", json!("")),
        ("id", json!("")),
        ("content_truncated", Value::Null),
        ("text_preview", json!("x".repeat(32769))),
    ] {
        let mut item = live();
        item[field] = value;
        assert!(
            decode(&format!("{prefix}event: live\ndata: {item}\n\n")).is_err(),
            "{field}"
        );
    }
    assert!(matches!(
        decode(&format!("data: {}", "x".repeat(MAX_EVENT))),
        Err(Error::ResponseTooLarge)
    ));
    assert!(matches!(
        decode(&"unknown: value\n".repeat(MAX_EVENT / 10)),
        Err(Error::ResponseTooLarge)
    ));
    let mut decoder = Decoder::new("42");
    decoder.push(0xff).unwrap();
    assert!(decoder.push(b'\n').is_err());
    let mut legacy = live();
    legacy.as_object_mut().unwrap().remove("run_id");
    assert_eq!(
        decode(&format!("{prefix}event: live\ndata: {legacy}\n\n"))
            .unwrap()
            .len(),
        1
    );
}
