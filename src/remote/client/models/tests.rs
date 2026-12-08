use super::*;
use serde_json::json;

fn value() -> Value {
    json!({"session_id":"42","version":"\"m1\"","engine":"codex","channel":"cli","model":null,"can_change":true,
        "channels":[{"id":"cli","name":"Native CLI","models":[]},
            {"id":{"provider":"service"},"name":"Configured service","models":[{"id":"model/a","name":"Model A"}]}]})
}

#[test]
fn model_catalog_rejects_wrong_identity_duplicate_choices_and_malformed_selections() {
    let catalog = Catalog::parse(value(), "42").unwrap();
    assert!(catalog.contains(&ModelChannel::Cli, None));
    assert!(catalog.contains(&ModelChannel::Provider("service".into()), Some("model/a")));
    assert!(!catalog.contains(&ModelChannel::Cli, Some("model/a")));
    assert!(Catalog::parse(value(), "43").is_err());
    let mut cases = vec![];
    for (key, invalid) in [
        ("version", json!("")),
        ("engine", json!("../codex")),
        ("can_change", json!("true")),
        ("channel", json!({"provider":"unknown"})),
        ("model", json!("not-listed")),
        ("channels", json!([])),
    ] {
        let mut changed = value();
        changed[key] = invalid;
        cases.push(changed);
    }
    let mut missing = value();
    missing.as_object_mut().unwrap().remove("model");
    cases.push(missing);
    let mut repeated = value();
    repeated["channels"][1] = repeated["channels"][0].clone();
    cases.push(repeated);
    let mut repeated = value();
    let item = repeated["channels"][1]["models"][0].clone();
    repeated["channels"][1]["models"]
        .as_array_mut()
        .unwrap()
        .push(item);
    cases.push(repeated);
    let mut oversized = value();
    oversized["channels"][1]["models"][0]["id"] = json!("x".repeat(513));
    cases.push(oversized);
    for invalid in cases {
        assert!(Catalog::parse(invalid, "42").is_err());
    }
    let mut busy = catalog.clone();
    busy.can_change = false;
    assert!(catalog.same_choices(&busy));
    busy.channels[1].models.clear();
    assert!(!catalog.same_choices(&busy));
}
