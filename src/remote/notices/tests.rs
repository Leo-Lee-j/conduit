use super::*;
use crate::{
    notifications::{Center, Lifecycle},
    remote::{client::Transport, hosts::HostProfile},
};

fn host(id: &str) -> RemoteHostState {
    let mut host = RemoteHostState::new(HostProfile {
        id: HostId(id.into()),
        name: id.into(),
        origin: "http://127.0.0.1:1".into(),
        transport: Transport::Manual,
        credential_id: "device".into(),
    });
    host.apply_system(json!({"host_epoch":"epoch", "notifications":{"sequence":0,"items":[]}}));
    host.snapshot.sessions.insert(
        "workspace".into(),
        vec![json!({
            "id":"1", "created_at":42, "title":"Remote task", "state":"idle",
        })],
    );
    host
}

fn set_feed(host: &mut RemoteHostState, feed: &CompletionLog) {
    host.snapshot.system.as_mut().unwrap()["notifications"] = feed.snapshot();
}

#[test]
fn short_turns_report_explicit_outcomes_once_and_initial_history_stays_silent() {
    let mut host = host("a");
    let mut feed = CompletionLog::default();
    feed.record(1, 42, "old", false, false);
    set_feed(&mut host, &feed);
    let mut hosts = BTreeMap::from([(host.profile.id.clone(), host)]);
    let mut tracker = Tracker::default();
    assert!(tracker.observe(&hosts).notices.is_empty());
    for (run, failed, cancelled) in [
        ("ok", false, false),
        ("bad", true, false),
        ("stop", true, true),
    ] {
        feed.record(1, 42, run, failed, cancelled);
    }
    set_feed(hosts.values_mut().next().unwrap(), &feed);
    let changes = tracker.observe(&hosts);
    assert_eq!(
        changes.notices.iter().map(|n| n.level).collect::<Vec<_>>(),
        [Level::Success, Level::Error, Level::Info]
    );
    assert!(tracker.observe(&hosts).notices.is_empty());
    // Status alone never invents a successful completion.
    let session = &mut hosts
        .values_mut()
        .next()
        .unwrap()
        .snapshot
        .sessions
        .get_mut("workspace")
        .unwrap()[0];
    session["state"] = json!("running");
    session["run_id"] = json!("not-finished");
    assert!(tracker.observe(&hosts).notices.is_empty());
    hosts
        .values_mut()
        .next()
        .unwrap()
        .snapshot
        .sessions
        .get_mut("workspace")
        .unwrap()[0]["state"] = json!("idle");
    assert!(tracker.observe(&hosts).notices.is_empty());
}

#[test]
fn waiting_requests_are_scoped_deduplicated_and_resolved_without_storing_secrets() {
    let mut hosts = BTreeMap::new();
    for id in ["a", "b"] {
        let mut host = host(id);
        let session = &mut host.snapshot.sessions.get_mut("workspace").unwrap()[0];
        session["state"] = json!("waiting_approval");
        session["run_id"] = json!("same-run");
        session["pending_request"] = json!({"ticket":"first", "detail":"DO NOT STORE"});
        session["text"] = json!("SECRET BODY");
        hosts.insert(host.profile.id.clone(), host);
    }
    let mut tracker = Tracker::default();
    let first = tracker.observe(&hosts);
    assert_eq!(first.notices.len(), 2);
    assert_eq!(first.active.len(), 2);
    assert_ne!(first.notices[0].target, first.notices[1].target);
    let mut center = Center::default();
    for notice in first.notices {
        center.publish(notice, 100);
    }
    let serialized = serde_json::to_string(&center.snapshot()).unwrap();
    assert!(!serialized.contains("SECRET"));
    assert!(!serialized.contains("DO NOT STORE"));
    let mut restored = Center::restore(serde_json::from_str(&serialized).unwrap(), 101).unwrap();
    assert_eq!(restored.records().len(), 2);
    assert!(matches!(
        restored.records()[0].target,
        Some(Target::RemoteSession { .. })
    ));
    // Restored active records have been resolved by history loading. A still
    // pending remote request must become actionable again on this new launch.
    for notice in Tracker::default().observe(&hosts).notices {
        restored.publish(notice, 102);
    }
    assert_eq!(
        restored
            .records()
            .iter()
            .filter(|r| r.lifecycle == Lifecycle::Active)
            .count(),
        2
    );
    assert!(tracker.observe(&hosts).notices.is_empty());
    let a = hosts.get_mut(&HostId("a".into())).unwrap();
    let session = &mut a.snapshot.sessions.get_mut("workspace").unwrap()[0];
    session["state"] = json!("waiting_input");
    session["pending_request"] = json!({"ticket":"second"});
    let second = tracker.observe(&hosts);
    assert_eq!(second.notices.len(), 1);
    for record in center.records().to_vec() {
        if !second.active.contains(record.key.as_ref().unwrap()) {
            center.resolve(record.key.as_ref().unwrap(), 101);
        }
    }
    assert_eq!(
        center
            .records()
            .iter()
            .filter(|r| r.lifecycle == Lifecycle::Resolved)
            .count(),
        1
    );
    hosts.clear();
    assert!(tracker.observe(&hosts).active.is_empty());
}

#[test]
fn disconnect_preserves_cursor_restart_resets_it_and_replacement_sessions_do_not_receive_results() {
    let host = host("a");
    let id = host.profile.id.clone();
    let mut hosts = BTreeMap::from([(id.clone(), host)]);
    let mut tracker = Tracker::default();
    tracker.observe(&hosts);
    let mut feed = CompletionLog::default();
    feed.record(1, 42, "during-outage", false, false);
    let host = hosts.get_mut(&id).unwrap();
    host.mark_failed("offline");
    set_feed(host, &feed);
    assert!(tracker.observe(&hosts).notices.is_empty());
    hosts.get_mut(&id).unwrap().status = HostStatus::Ready;
    assert_eq!(tracker.observe(&hosts).notices.len(), 1);
    let host = hosts.get_mut(&id).unwrap();
    host.epoch = Some("new-epoch".into());
    feed.record(1, 42, "before-new-baseline", false, false);
    set_feed(host, &feed);
    assert!(tracker.observe(&hosts).notices.is_empty());
    let host = hosts.get_mut(&id).unwrap();
    host.snapshot.sessions.get_mut("workspace").unwrap()[0]["created_at"] = json!(43);
    feed.record(1, 42, "wrong-incarnation", false, false);
    set_feed(host, &feed);
    assert!(tracker.observe(&hosts).notices.is_empty());
    hosts.clear();
    tracker.observe(&hosts);
    let mut replacement = self::host("a");
    set_feed(&mut replacement, &feed);
    hosts.insert(id, replacement);
    assert!(tracker.observe(&hosts).notices.is_empty());
}

#[test]
fn completion_log_is_bounded_and_legacy_hosts_remain_usable() {
    let mut feed = CompletionLog::default();
    for i in 0..200 {
        feed.record(1, 42, &format!("run{i}"), false, false);
    }
    let data = feed.snapshot();
    assert_eq!(data["sequence"], 200);
    assert_eq!(data["items"].as_array().unwrap().len(), MAX_COMPLETIONS);
    assert_eq!(data["items"][0]["sequence"], 73);
    let mut host = host("old");
    host.snapshot.system = Some(json!({"host_epoch":"epoch"}));
    host.snapshot.sessions.get_mut("workspace").unwrap()[0] =
        json!({"id":"1", "state":"waiting_input", "run_id":"r"});
    assert!(
        Tracker::default()
            .observe(&BTreeMap::from([(host.profile.id.clone(), host)]))
            .notices
            .is_empty()
    );
}
