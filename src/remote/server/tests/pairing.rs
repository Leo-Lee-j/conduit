use super::*;

fn submit(fixture: &Fixture, link: &str) -> u16 {
    fixture.host.identity().next_pair_attempt = None;
    fixture
        .agent
        .post(fixture.api("/auth/pair"))
        .header("Origin", fixture.host.origin())
        .send_json(
            json!({"secret": link.split_once("#pair=").unwrap().1, "device_name": "QR phone"}),
        )
        .unwrap()
        .status()
        .as_u16()
}

#[test]
fn pairing_links_share_deadline_refresh_invalidates_and_success_consumes() {
    let fixture = Fixture::new();
    let first = fixture.host.pairing_link(false).unwrap();
    let initial = fixture.host.identity().pair.as_ref().unwrap().1;
    assert_eq!(fixture.host.link().unwrap(), first.url());
    assert_eq!(fixture.host.identity().pair.as_ref().unwrap().1, initial);
    assert!(
        fixture
            .host
            .pairing_remaining(&first)
            .is_some_and(|n| n > 0 && n <= PAIR_LIFETIME)
    );
    let refreshed = fixture.host.pairing_link(true).unwrap();
    assert_ne!(first.url(), refreshed.url());
    assert!(fixture.host.pairing_remaining(&first).is_none());
    assert_eq!(submit(&fixture, first.url()), 401);
    assert_eq!(submit(&fixture, refreshed.url()), 200);
    assert!(fixture.host.pairing_remaining(&refreshed).is_none());
    assert_eq!(submit(&fixture, refreshed.url()), 401);
    assert_eq!(fixture.host.paired_devices().len(), 1);
    let next = fixture.host.pairing_link(false).unwrap();
    assert_ne!(next.url(), refreshed.url());
    fixture.host.stop();
    assert!(fixture.host.pairing_remaining(&next).is_none());
    assert!(fixture.host.pairing_link(false).is_err());
    assert!(fixture.host.pairing_link(true).is_err());
}

#[test]
fn pairing_expiry_never_renews_by_observation_or_accepts_an_expired_code() {
    let fixture = Fixture::new();
    let first = fixture.host.pairing_link(false).unwrap();
    let expired_at = now();
    fixture.host.identity().pair.as_mut().unwrap().1 = expired_at;
    assert!(fixture.host.pairing_remaining(&first).is_none());
    assert_eq!(submit(&fixture, first.url()), 401);
    assert_eq!(fixture.host.identity().pair.as_ref().unwrap().1, expired_at);
    let next = fixture.host.pairing_link(false).unwrap();
    assert_ne!(next.url(), first.url());
    assert!(fixture.host.pairing_remaining(&next).is_some());
    fixture.host.revoke().unwrap();
    assert!(fixture.host.pairing_remaining(&next).is_none());
}
