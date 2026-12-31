use super::*;

fn discussion(helpers: [u8; 2]) -> Discussion {
    let routes = ["a", "b"].map(|name| Route {
        provider: name.into(),
        model: name.into(),
        destination: format!("https://{name}.example/"),
        fingerprint: format!("{name}-route"),
    });
    Discussion::new(std::env::temp_dir(), "goal".into(), [1, 2], 3)
        .unwrap()
        .with_direct_plan(Plan::new(routes, "shared".into(), helpers, None))
        .unwrap()
}

fn parents(d: &mut Discussion) {
    let first = d.next_direct().unwrap();
    let second = d.next_direct().unwrap();
    assert!(first.job.is_none() && second.job.is_none());
    assert_eq!(d.usage(), (2, 0));
    assert!(d.next_direct().is_none());
    for parent in [first, second] {
        assert!(d.release_direct(&parent));
        assert!(!d.release_direct(&parent));
    }
}

fn release(d: &mut Discussion, role: Role) -> Dispatch {
    let dispatch = d.next_direct().unwrap();
    let job = dispatch.job.as_ref().unwrap();
    assert_eq!(job.role, role);
    assert_eq!(job.goal, "goal");
    assert_eq!(job.material, "shared");
    assert!(d.usage().0 <= MAX_CONCURRENT);
    assert!(d.release_direct(&dispatch));
    assert!(!d.release_direct(&dispatch));
    dispatch
}

#[test]
fn default_run_isolates_proposals_and_dispatches_one_host() {
    let mut d = discussion([1, 1]);
    parents(&mut d);
    let a = release(&mut d, Role::Helper(Seat::First, 0));
    let b = release(&mut d, Role::Helper(Seat::Second, 0));
    assert_eq!(d.usage(), (4, 2));
    assert!(d.next_direct().is_none());
    assert!(a.job.unwrap().inputs.is_empty());
    assert!(b.job.unwrap().inputs.is_empty());
    d.settle_direct(b.id, Reply::Text("b helper".into()));
    d.settle_direct(a.id, Reply::Text("a helper".into()));
    let a = release(&mut d, Role::Proposal(Seat::First));
    let b = release(&mut d, Role::Proposal(Seat::Second));
    assert_eq!(a.job.unwrap().inputs, [(Seat::First, "a helper".into())]);
    assert_eq!(b.job.unwrap().inputs, [(Seat::Second, "b helper".into())]);
    assert!(d.settle_direct(b.id, Reply::Text("b".into())));
    assert!(d.next_direct().is_none());
    assert!(d.settle_direct(a.id, Reply::Text("a".into())));
    assert!(!d.settle_direct(b.id, Reply::Text("duplicate".into())));
    let host = release(&mut d, Role::Host);
    let job = host.job.unwrap();
    assert_eq!(job.route.model, "a");
    assert_eq!(
        job.inputs,
        [(Seat::First, "a".into()), (Seat::Second, "b".into())]
    );
    assert!(d.next_direct().is_none());
    assert!(d.settle_direct(host.id, Reply::Text("decision".into())));
    assert_eq!(d.direct_host_output(), Some("decision"));
    assert!(d.next_direct().is_none());
    assert_eq!(d.usage(), (0, 0));
}

#[test]
fn inherited_limits_rotate_six_helpers_across_two_available_slots() {
    let mut d = discussion([3, 3]);
    d.set_child_limits(3, [None; 2]);
    parents(&mut d);
    let mut active = [
        release(&mut d, Role::Helper(Seat::First, 0)),
        release(&mut d, Role::Helper(Seat::Second, 0)),
    ];
    for round in 1..3 {
        assert_eq!(d.usage(), (4, 2));
        assert!(d.next_direct().is_none());
        for seat in Seat::ALL {
            assert!(d.settle_direct(active[seat.index()].id, Reply::Text("done".into())));
            active[seat.index()] = release(&mut d, Role::Helper(seat, round));
        }
    }
    assert_eq!(d.usage(), (4, 2));
    assert!(d.next_direct().is_none());
}

#[test]
fn lowering_limits_withdraws_saved_intents_and_preserves_in_flight_calls() {
    let mut d = discussion([1, 1]);
    parents(&mut d);
    let live = release(&mut d, Role::Helper(Seat::First, 0));
    let waiting = d.next_direct().unwrap();
    d.set_child_limits(1, [None, Some(0)]);
    assert!(!d.release_direct(&waiting));
    assert!(d.settle_direct(waiting.id, Reply::Failed("withdrawn".into())));
    assert_eq!(d.usage(), (3, 1));
    release(&mut d, Role::Proposal(Seat::Second));
    d.set_child_limits(0, [None; 2]);
    assert_eq!(d.usage(), (3, 1));
    assert!(d.settle_direct(live.id, Reply::Text("done".into())));
    release(&mut d, Role::Proposal(Seat::First));
}

#[test]
fn stopped_and_late_dispatches_cannot_progress_and_can_be_retried() {
    let mut d = discussion([3, 3]);
    d.set_child_limits(0, [None; 2]);
    parents(&mut d);
    let a = release(&mut d, Role::Proposal(Seat::First));
    let b = d.next_direct().unwrap();
    d.stop_direct();
    assert_eq!(d.usage(), (1, 0));
    assert!(!d.release_direct(&b));
    assert!(d.settle_direct(a.id, Reply::Text("late".into())));
    assert!(!d.settle_direct(a.id, Reply::Text("duplicate".into())));
    assert!(d.proposal_output(Seat::First).is_none());
    assert!(d.direct_needs_retry(a.id, Role::Proposal(Seat::First)));
    assert!(d.next_direct().is_none());
    assert!(d.resume());
    assert!(d.retry_direct(Role::Proposal(Seat::First)));
    assert!(!d.direct_needs_retry(a.id, Role::Proposal(Seat::First)));
    assert!(d.retry_direct(Role::Proposal(Seat::Second)));
}

#[test]
fn unknown_reply_and_restart_hold_slots_without_replay() {
    let mut d = discussion([1, 1]);
    parents(&mut d);
    let running = release(&mut d, Role::Helper(Seat::First, 0));
    let waiting = d.next_direct().unwrap();
    let mut restored: Discussion =
        serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
    restored.recover();
    assert_eq!(restored.usage(), (2, 2));
    assert!(!restored.release_direct(&waiting));
    assert!(!restored.resume());
    assert!(restored.next_direct().is_none());

    assert!(d.settle_direct(running.id, Reply::Unknown("uncertain".into())));
    assert_eq!(d.usage(), (1, 1));
    assert_eq!(d.phase(), Phase::Paused);
    assert!(!d.resume());
    assert!(!d.release_direct(&waiting));
    assert!(d.next_direct().is_none());
}

#[test]
fn restart_discards_local_parent_gate_and_keeps_http_intent() {
    let mut d = discussion([0, 0]);
    let gate = d.next_direct().unwrap();
    let mut local: Discussion = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
    local.recover();
    assert_eq!(local.usage(), (0, 0));
    assert!(!local.release_direct(&gate));
    assert!(local.next_direct().is_none());
    assert!(local.resume());
    assert!(local.retry_direct(Role::Proposal(Seat::First)));

    assert!(d.release_direct(&gate));
    let other_gate = d.next_direct().unwrap();
    assert!(d.release_direct(&other_gate));
    let model = d.next_direct().unwrap();
    assert!(model.job.is_some());
    let mut pending: Discussion =
        serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
    pending.recover();
    assert_eq!(pending.usage(), (1, 0));
    assert!(!pending.release_direct(&model));
}
