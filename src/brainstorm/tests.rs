use super::*;

fn discussion() -> Discussion {
    Discussion::new(
        std::env::temp_dir(),
        "Compare alternatives".into(),
        [10, 20],
        30,
    )
    .unwrap()
}

fn output(key: &str) -> Option<OutputRef> {
    Some(OutputRef {
        item_key: key.into(),
    })
}

fn start(d: &mut Discussion, seat: Seat, control: ChildControl) -> RunId {
    let id = d.reserve_proposal(seat, control).unwrap();
    assert!(d.launch(id));
    id
}

#[test]
fn total_capacity_is_shared_and_released_once() {
    let mut d = discussion();
    d.set_child_limits(4, [None; 2]);
    let a = start(&mut d, Seat::First, ChildControl::Managed);
    let b = start(&mut d, Seat::Second, ChildControl::Managed);
    let child = d.reserve_child(a).unwrap();
    let reserved = d.reserve_child(b).unwrap();
    assert_eq!(d.usage(), (4, 2));
    assert_eq!(d.reserve_child(a), Err(AdmissionError::TotalLimit));
    assert!(d.launch(child));
    assert!(!d.launch(child));
    assert!(d.observe(child, RunState::AwaitingApproval));
    assert!(d.observe(child, RunState::Stopping));
    assert!(d.observe(child, RunState::Unknown));
    assert_eq!(d.usage(), (4, 2));
    assert!(d.finish(child, None, false));
    assert!(!d.finish(child, None, false));
    assert!(d.launch(reserved));
    assert_eq!(
        d.reserve_child(reserved),
        Err(AdmissionError::ChildControlUnavailable)
    );
    assert_eq!(d.usage(), (3, 1));
}

#[test]
fn limit_decrease_blocks_saved_dispatch_but_keeps_running_children() {
    let mut d = discussion();
    let a = start(&mut d, Seat::First, ChildControl::Managed);
    let b = start(&mut d, Seat::Second, ChildControl::Managed);
    let child = d.reserve_child(a).unwrap();
    assert_eq!(d.reserve_child(a), Err(AdmissionError::SessionChildLimit));
    assert!(d.launch(child));
    let pending = d.reserve_child(b).unwrap();
    d.set_child_limits(1, [None, Some(0)]);
    assert!(!d.launch(pending));
    assert_eq!(d.usage(), (4, 2));
    assert!(d.finish(pending, None, false));
    assert_eq!(
        d.reserve_child(b),
        Err(AdmissionError::DiscussionChildLimit)
    );
    assert!(d.finish(child, None, false));
    assert_eq!(d.reserve_child(b), Err(AdmissionError::SessionChildLimit));
    d.set_child_limits(0, [None; 2]);
    assert_eq!(
        d.reserve_child(a),
        Err(AdmissionError::DiscussionChildLimit)
    );
}

#[test]
fn static_quota_is_reserved_once_and_requires_termination_proof() {
    let mut d = discussion();
    d.set_child_limits(4, [None; 2]);
    let a = start(&mut d, Seat::First, ChildControl::Static(2));
    assert_eq!(d.usage(), (3, 2));
    assert_eq!(
        d.reserve_proposal(Seat::Second, ChildControl::Static(1)),
        Err(AdmissionError::TotalLimit)
    );
    assert_eq!(
        d.reserve_child(a),
        Err(AdmissionError::ChildControlUnavailable)
    );
    let b = start(&mut d, Seat::Second, ChildControl::Disabled);
    assert_eq!(d.usage(), (4, 2));
    d.set_child_limits(0, [None; 2]);
    assert!(!d.finish(a, output("a"), false));
    assert_eq!(d.usage(), (4, 2));
    assert!(d.finish(a, output("a"), true));
    assert_eq!(d.usage(), (1, 0));
    assert!(d.finish(b, output("b"), false));
}

#[test]
fn host_waits_for_capacity_and_uses_only_unskipped_results() {
    let mut d = discussion();
    d.set_child_limits(4, [None; 2]);
    let a = start(&mut d, Seat::First, ChildControl::Managed);
    let b = start(&mut d, Seat::Second, ChildControl::Disabled);
    assert!(d.finish(b, output("b"), false));
    let children: Vec<_> = (0..3)
        .map(|_| {
            let child = d.reserve_child(a).unwrap();
            assert!(d.launch(child));
            child
        })
        .collect();
    assert!(d.skip_proposal(Seat::First));
    assert_eq!(d.phase(), Phase::HostReady);
    assert_eq!(d.reserve_host(), Err(AdmissionError::TotalLimit));
    assert!(d.finish(a, output("a"), false));
    assert!(d.proposal_output(Seat::First).is_none());
    assert_eq!(d.usage(), (3, 3));
    let host = d.reserve_host().unwrap();
    assert!(d.launch(host));
    assert_eq!(d.reserve_host(), Err(AdmissionError::WrongPhase));
    assert_eq!(
        d.reserve_child(host),
        Err(AdmissionError::ChildControlUnavailable)
    );
    assert_eq!(d.usage(), (4, 3));
    assert!(d.finish(host, output("host"), false));
    assert_eq!(d.phase(), Phase::Complete);
    for child in children {
        assert!(d.finish(child, None, false));
    }
    assert_eq!(d.usage(), (0, 0));
}

#[test]
fn revision_separates_settlement_from_progress() {
    let mut d = discussion();
    let old = start(&mut d, Seat::First, ChildControl::Disabled);
    let pending = d
        .reserve_proposal(Seat::Second, ChildControl::Disabled)
        .unwrap();
    d.revise("New goal".into()).unwrap();
    assert!(!d.launch(pending));
    assert_eq!(
        d.reserve_proposal(Seat::First, ChildControl::Disabled),
        Err(AdmissionError::SessionBusy)
    );
    assert!(d.finish(old, output("stale"), false));
    assert!(d.finish(pending, None, false));
    assert!(d.proposal_output(Seat::First).is_none());
    let b = start(&mut d, Seat::Second, ChildControl::Disabled);
    let a = start(&mut d, Seat::First, ChildControl::Disabled);
    assert!(d.finish(b, output("b"), false));
    assert!(d.finish(a, output("a"), false));
    assert!(!d.finish(old, output("duplicate"), false));
    assert_eq!(d.phase(), Phase::HostReady);
}

#[test]
fn serialized_reservations_do_not_replay_after_restart() {
    let mut d = discussion();
    let a = d
        .reserve_proposal(Seat::First, ChildControl::Static(1))
        .unwrap();
    let b = start(&mut d, Seat::Second, ChildControl::Disabled);
    let mut restored: Discussion =
        serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    restored.recover();
    assert_eq!(restored.usage(), (3, 1));
    assert_eq!(restored.phase(), Phase::Paused);
    assert!(!restored.launch(a));
    assert!(!restored.resume());
    assert!(restored.finish(b, output("unresolved"), false));
    assert!(!restored.finish(a, None, false));
    assert!(restored.finish(a, None, true));
    assert!(restored.resume());
    assert!(restored.proposal_output(Seat::Second).is_none());
    assert_eq!(restored.phase(), Phase::Proposals);
    assert_eq!(restored.usage(), (0, 0));
}
