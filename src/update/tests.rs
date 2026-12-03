use super::*;
#[test]
fn download_addresses_reject_untrusted_hosts_and_transport() {
    let _locale = crate::test_support::chinese();
    for address in [
        "http://github.com/x",
        "https://github.com.evil.test/x",
        "https://user@github.com/x",
        "https://github.com:444/x",
        "file:///x",
    ] {
        assert!(allowed_url(address).is_err(), "{address}");
    }
    assert!(allowed_url("https://release-assets.githubusercontent.com/test?token=test").is_ok());
}
#[test]
fn preferences_are_backward_compatible() {
    let _locale = crate::test_support::chinese();
    let p: Preferences = serde_json::from_str("{}").unwrap();
    assert!(p.auto_check && p.auto_download && !p.auto_install && !p.include_beta);
    let mut p = p;
    p.include_beta = true;
    let restored: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(restored.include_beta);
    let old: LastCheck =
        serde_json::from_str(r#"{"checked_at":123,"result":{"kind":"current"}}"#).unwrap();
    assert!(!old.include_beta);
    assert!(old.beta_warning.is_none());
    // Older versions know only these result variants; optional channel fields
    // must not make their shared settings unreadable.
    #[derive(Deserialize)]
    struct LegacyLastCheck {
        result: CheckResult,
    }
    let partial = LastCheck {
        checked_at: 123,
        include_beta: true,
        beta_warning: Some("Beta service unavailable".into()),
        result: CheckResult::Available {
            version: "0.3.29".into(),
        },
    };
    let legacy: LegacyLastCheck =
        serde_json::from_slice(&serde_json::to_vec(&partial).unwrap()).unwrap();
    assert!(matches!(legacy.result, CheckResult::Available { .. }));
}

#[test]
fn metadata_retries_transient_failures_with_bounded_backoff() {
    let _locale = crate::test_support::chinese();
    let mut attempts = 0;
    let mut waits = Vec::new();
    let value = retry_metadata(
        || {
            attempts += 1;
            match attempts {
                1 => Err(ureq::Error::ConnectionFailed.into()),
                2 => Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into()),
                _ => Ok(b"complete response".to_vec()),
            }
        },
        |delay| waits.push(delay),
    )
    .unwrap();
    assert_eq!(value, b"complete response");
    assert_eq!(attempts, 3);
    assert_eq!(waits, [Duration::from_millis(500), Duration::from_secs(1)]);
}

#[test]
fn metadata_stops_after_three_attempts_and_keeps_the_failure() {
    let _locale = crate::test_support::chinese();
    let mut attempts = 0;
    let error = retry_metadata::<()>(
        || {
            attempts += 1;
            Err(anyhow::Error::new(ureq::Error::StatusCode(503)).context("service unavailable"))
        },
        |_| {},
    )
    .unwrap_err();
    assert_eq!(attempts, 3);
    assert!(matches!(
        error.downcast_ref::<ureq::Error>(),
        Some(ureq::Error::StatusCode(503))
    ));
}

#[test]
fn permanent_and_security_failures_are_not_retried() {
    let _locale = crate::test_support::chinese();
    for error in [
        anyhow::Error::new(ureq::Error::StatusCode(404)),
        anyhow::Error::new(ureq::Error::StatusCode(403)),
        anyhow::Error::new(ureq::Error::Tls("certificate verification failed")),
        anyhow::anyhow!("metadata exceeds size limit"),
        allowed_url("https://untrusted.example/update.json").unwrap_err(),
    ] {
        let mut error = Some(error);
        assert!(
            retry_metadata::<()>(
                || Err(error.take().expect("must not retry permanent errors")),
                |_| panic!("must not wait on permanent errors"),
            )
            .is_err()
        );
    }
    for status in [408, 429, 500, 502, 503, 504] {
        assert!(transient(&anyhow::Error::new(ureq::Error::StatusCode(
            status
        ))));
    }
}

fn signed_release(version: &str) -> (Release, String) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signer, SigningKey};
    let manifest = Manifest {
        schema: 1,
        version: version.into(),
        target: "x86_64-pc-windows-msvc".into(),
        filename: format!("Conduit-{version}-windows-x64-setup.exe"),
        url: format!(
            "https://github.com/{REPOSITORY}/releases/download/v{version}/Conduit-{version}-windows-x64-setup.exe"
        ),
        size: 123,
        sha256: "a".repeat(64),
        published_at: "2026-11-08T09:30:00Z".into(),
        notes: "Test release".into(),
        min_updater_version: 1,
    };
    let raw = serde_json::to_vec(&manifest).unwrap();
    let signer = SigningKey::from_bytes(&[7; 32]);
    let signature = STANDARD.encode(signer.sign(&raw).to_bytes());
    (
        Release {
            manifest,
            raw,
            signature,
        },
        STANDARD.encode(signer.verifying_key().as_bytes()),
    )
}

fn api_response(release: &Release) -> serde_json::Value {
    let version = &release.manifest.version;
    serde_json::json!({
        "tag_name": format!("v{version}"), "draft": false, "prerelease": !semver::Version::parse(version).unwrap().pre.is_empty(),
        "assets": [
            { "name": "update.json", "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/v{version}/update.json") },
            { "name": "update.json.sig", "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/v{version}/update.json.sig") },
            { "name": release.manifest.filename, "browser_download_url": release.manifest.url },
        ],
    })
}

fn check_responses(
    responses: Vec<(String, Result<Vec<u8>>)>,
    key: &str,
    current: &str,
) -> Result<Option<Release>> {
    let mut responses = responses.into_iter();
    let result = check_release_with(
        |url| {
            let (expected, response) = responses.next().expect("unexpected fetch or fallback");
            assert_eq!(url, expected);
            response
        },
        key,
        current,
    );
    assert!(
        responses.next().is_none(),
        "not all expected requests were sent"
    );
    result
}

fn api_url() -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/releases/latest")
}

fn list_url(page: usize) -> String {
    format!(
        "https://api.github.com/repos/{REPOSITORY}/releases?per_page={RELEASES_PER_PAGE}&page={page}"
    )
}

fn channel_responses(
    responses: Vec<(String, Result<Vec<u8>>)>,
    key: &str,
    current: &str,
    include_beta: bool,
) -> Result<Event> {
    let mut responses = responses.into_iter();
    let result = check_channels_with(
        |url| {
            let (expected, response) = responses.next().expect("unexpected fetch or fallback");
            assert_eq!(url, expected);
            response
        },
        key,
        current,
        include_beta,
    );
    assert!(
        responses.next().is_none(),
        "not all expected requests were sent"
    );
    result
}

fn release_responses(release: &Release) -> Vec<(String, Result<Vec<u8>>)> {
    let api = api_response(release);
    vec![
        (
            api["assets"][0]["browser_download_url"]
                .as_str()
                .unwrap()
                .into(),
            Ok(release.raw.clone()),
        ),
        (
            api["assets"][1]["browser_download_url"]
                .as_str()
                .unwrap()
                .into(),
            Ok(release.signature.as_bytes().to_vec()),
        ),
    ]
}

#[test]
fn beta_checks_select_by_semver_and_include_stable_promotions() {
    let _locale = crate::test_support::chinese();
    for (current, versions, expected) in [
        ("0.3.28", vec!["0.3.29-beta.1"], Some("0.3.29-beta.1")),
        (
            "0.3.29-beta.1",
            vec!["0.3.29-beta.2", "0.3.29-beta.10"],
            Some("0.3.29-beta.10"),
        ),
        (
            "0.3.29-beta.2",
            vec!["0.3.29", "0.3.29-beta.10"],
            Some("0.3.29"),
        ),
        ("0.3.29", vec!["0.3.29-beta.10", "0.3.28"], None),
        ("0.3.29-beta.2", vec!["0.3.29-beta.2"], None),
        ("0.3.29", vec!["0.3.30-beta.1", "0.3.30"], Some("0.3.30")),
    ] {
        let (_, key) = signed_release(current);
        let releases: Vec<_> = versions
            .iter()
            .map(|version| api_response(&signed_release(version).0))
            .collect();
        let mut responses = vec![(list_url(1), Ok(serde_json::to_vec(&releases).unwrap()))];
        if let Some(expected) = expected {
            responses.extend(release_responses(&signed_release(expected).0));
        }
        let Event::Checked(found) = channel_responses(responses, &key, current, true).unwrap()
        else {
            panic!("expected a complete check for {current}");
        };
        assert_eq!(
            found.as_ref().map(|r| r.manifest.version.as_str()),
            expected,
            "{current}: {versions:?}"
        );
    }
}

#[test]
fn beta_discovery_reads_later_pages_and_ignores_drafts_and_other_channels() {
    let _locale = crate::test_support::chinese();
    let (old, key) = signed_release("0.3.29-beta.2");
    let mut entries = vec![api_response(&old); RELEASES_PER_PAGE];
    entries[0] = api_response(&signed_release("9.0.0-beta.1").0);
    entries[0]["draft"] = true.into();
    entries[1] = api_response(&signed_release("9.0.0-alpha.1").0);
    entries[2] = api_response(&signed_release("9.0.0-rc.1").0);
    entries[3] = api_response(&signed_release("9.0.0+build.1").0);
    entries[4] = api_response(&signed_release("9.0.0-beta.1").0);
    entries[4]["prerelease"] = false.into();
    entries[5] = api_response(&signed_release("9.0.0").0);
    entries[5]["prerelease"] = true.into();
    entries[6]["tag_name"] = "nightly".into();
    let (newest, _) = signed_release("0.3.29-beta.10");
    let mut responses = vec![
        (list_url(1), Ok(serde_json::to_vec(&entries).unwrap())),
        (
            list_url(2),
            Ok(serde_json::to_vec(&vec![api_response(&newest)]).unwrap()),
        ),
    ];
    responses.extend(release_responses(&newest));
    let Event::Checked(Some(found)) = channel_responses(responses, &key, "0.3.28", true).unwrap()
    else {
        panic!("expected the later page's Beta");
    };
    assert_eq!(found.manifest.version, "0.3.29-beta.10");
}

#[test]
fn beta_outage_reports_partial_stable_results_instead_of_current() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.29");
    for current in ["0.3.28", "0.3.30-beta.1"] {
        let mut responses = vec![
            (list_url(1), Err(ureq::Error::StatusCode(429).into())),
            (
                api_url(),
                Ok(serde_json::to_vec(&api_response(&release)).unwrap()),
            ),
        ];
        if current == "0.3.28" {
            responses.extend(release_responses(&release));
        }
        let Event::BetaUnavailable {
            release: found,
            message,
        } = channel_responses(responses, &key, current, true).unwrap()
        else {
            panic!("must report an incomplete Beta check");
        };
        assert_eq!(found.is_some(), current == "0.3.28");
        assert!(message.contains("429"));
    }
}

#[test]
fn beta_security_failures_and_incomplete_pagination_never_fall_back() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.29-beta.1");
    for response in [
        Ok(b"not JSON".to_vec()),
        Err(ureq::Error::Tls("invalid certificate").into()),
    ] {
        assert!(channel_responses(vec![(list_url(1), response)], &key, "0.3.28", true).is_err());
    }
    for fault in ["signature", "version", "asset"] {
        let mut api = api_response(&release);
        let mut corrupt = release.clone();
        match fault {
            "signature" => corrupt.raw.push(b' '),
            "version" => api["tag_name"] = "v0.3.29-beta.2".into(),
            "asset" => {
                api["assets"].as_array_mut().unwrap().pop();
            }
            _ => unreachable!(),
        }
        let mut responses = vec![(list_url(1), Ok(serde_json::to_vec(&vec![api]).unwrap()))];
        responses.extend(release_responses(&corrupt));
        assert!(
            channel_responses(responses, &key, "0.3.28", true).is_err(),
            "{fault}"
        );
    }
    let page = serde_json::to_vec(&vec![api_response(&release); RELEASES_PER_PAGE]).unwrap();
    let responses = (1..=MAX_RELEASE_PAGES)
        .map(|n| (list_url(n), Ok(page.clone())))
        .collect();
    assert!(channel_responses(responses, &key, "0.3.28", true).is_err());
}

#[test]
fn stable_policy_blocks_beta_in_api_and_signed_fallback_without_downgrading() {
    let _locale = crate::test_support::chinese();
    let (beta, key) = signed_release("0.3.29-beta.1");
    for marked in [true, false] {
        let mut api = api_response(&beta);
        api["prerelease"] = marked.into();
        assert!(matches!(
            channel_responses(
                vec![(api_url(), Ok(serde_json::to_vec(&api).unwrap()))],
                &key,
                "0.3.28",
                false
            )
            .unwrap(),
            Event::Checked(None)
        ));
    }
    let responses = vec![
        (api_url(), Err(ureq::Error::StatusCode(403).into())),
        (
            format!("https://github.com/{REPOSITORY}/releases/latest/download/update.json"),
            Ok(beta.raw.clone()),
        ),
        (
            format!(
                "https://github.com/{REPOSITORY}/releases/download/v{}/update.json.sig",
                beta.manifest.version
            ),
            Ok(beta.signature.as_bytes().to_vec()),
        ),
    ];
    assert!(matches!(
        channel_responses(responses, &key, "0.3.28", false).unwrap(),
        Event::Checked(None)
    ));
    for (current, expected) in [("0.3.29-beta.1", false), ("0.3.27-beta.1", true)] {
        let (stable, _) = signed_release("0.3.28");
        let mut responses = vec![(
            api_url(),
            Ok(serde_json::to_vec(&api_response(&stable)).unwrap()),
        )];
        if expected {
            responses.extend(release_responses(&stable));
        }
        let Event::Checked(found) = channel_responses(responses, &key, current, false).unwrap()
        else {
            panic!("expected complete check");
        };
        assert_eq!(found.is_some(), expected);
    }
}

#[test]
fn api_outage_uses_official_signed_manifest_and_version_pinned_signature() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.0");
    for error in [
        ureq::Error::StatusCode(403),
        ureq::Error::StatusCode(429),
        ureq::Error::StatusCode(503),
        ureq::Error::ConnectionFailed,
    ] {
        let found = check_responses(
            vec![
                (api_url(), Err(error.into())),
                (
                    format!("https://github.com/{REPOSITORY}/releases/latest/download/update.json"),
                    Ok(release.raw.clone()),
                ),
                (
                    format!(
                        "https://github.com/{REPOSITORY}/releases/download/v0.3.0/update.json.sig"
                    ),
                    Ok(release.signature.as_bytes().to_vec()),
                ),
            ],
            &key,
            "0.2.4",
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.manifest.version, "0.3.0");
        assert_eq!(found.raw, release.raw);
    }
}

#[test]
fn fallback_rejects_bad_signatures_unsafe_sources_and_non_upgrades() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.0");
    let latest = format!("https://github.com/{REPOSITORY}/releases/latest/download/update.json");
    let signature =
        format!("https://github.com/{REPOSITORY}/releases/download/v0.3.0/update.json.sig");
    let mut tampered = release.raw.clone();
    tampered.push(b' '); // Still valid JSON, but the signature no longer matches.
    let error = check_responses(
        vec![
            (api_url(), Err(ureq::Error::StatusCode(403).into())),
            (latest.clone(), Ok(tampered)),
            (signature.clone(), Ok(release.signature.as_bytes().to_vec())),
        ],
        &key,
        "0.2.4",
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("签名验证失败"));

    let mut unsafe_manifest = release.manifest.clone();
    unsafe_manifest.url = "https://untrusted.example/installer.exe".into();
    assert!(
        check_responses(
            vec![
                (api_url(), Err(ureq::Error::StatusCode(403).into())),
                (
                    latest.clone(),
                    Ok(serde_json::to_vec(&unsafe_manifest).unwrap())
                ),
            ],
            &key,
            "0.2.4"
        )
        .is_err()
    );

    for current in ["0.3.0", "0.4.0"] {
        assert!(
            check_responses(
                vec![
                    (api_url(), Err(ureq::Error::StatusCode(403).into())),
                    (latest.clone(), Ok(release.raw.clone())),
                    (signature.clone(), Ok(release.signature.as_bytes().to_vec())),
                ],
                &key,
                current
            )
            .unwrap()
            .is_none()
        );
    }
}

#[test]
fn successful_api_check_validates_manifest_and_assets_without_fallback() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.0");
    let api = api_response(&release);
    let found = check_responses(
        vec![
            (api_url(), Ok(serde_json::to_vec(&api).unwrap())),
            (
                api["assets"][0]["browser_download_url"]
                    .as_str()
                    .unwrap()
                    .into(),
                Ok(release.raw.clone()),
            ),
            (
                api["assets"][1]["browser_download_url"]
                    .as_str()
                    .unwrap()
                    .into(),
                Ok(release.signature.as_bytes().to_vec()),
            ),
        ],
        &key,
        "0.2.4",
    )
    .unwrap()
    .unwrap();
    assert_eq!(found.manifest.version, "0.3.0");
}

#[test]
fn invalid_api_releases_and_signatures_do_not_trigger_fallback() {
    let _locale = crate::test_support::chinese();
    let (release, key) = signed_release("0.3.0");
    for fault in ["tag", "asset", "signature"] {
        let mut api = api_response(&release);
        let mut raw = release.raw.clone();
        match fault {
            "tag" => api["tag_name"] = "v0.4.0".into(),
            "asset" => api["assets"]
                .as_array_mut()
                .unwrap()
                .pop()
                .map(|_| ())
                .unwrap(),
            "signature" => raw.push(b' '),
            _ => unreachable!(),
        }
        assert!(
            check_responses(
                vec![
                    (api_url(), Ok(serde_json::to_vec(&api).unwrap())),
                    (
                        api["assets"][0]["browser_download_url"]
                            .as_str()
                            .unwrap()
                            .into(),
                        Ok(raw)
                    ),
                    (
                        api["assets"][1]["browser_download_url"]
                            .as_str()
                            .unwrap()
                            .into(),
                        Ok(release.signature.as_bytes().to_vec())
                    ),
                ],
                &key,
                "0.2.4"
            )
            .is_err(),
            "{fault}"
        );
    }
    assert!(check_responses(vec![(api_url(), Ok(b"not JSON".to_vec()))], &key, "0.2.4").is_err());
    assert!(
        check_responses(
            vec![(
                api_url(),
                Err(ureq::Error::Tls("invalid certificate").into())
            )],
            &key,
            "0.2.4"
        )
        .is_err()
    );
    assert!(check_responses(Vec::new(), "", "0.2.4").is_err());
}

#[test]
fn absent_releases_remain_no_update_but_failed_fallbacks_remain_errors() {
    let _locale = crate::test_support::chinese();
    let (_, key) = signed_release("0.3.0");
    assert!(
        check_responses(
            vec![(api_url(), Err(ureq::Error::StatusCode(404).into()))],
            &key,
            "0.2.4"
        )
        .unwrap()
        .is_none()
    );
    let error = check_responses(
        vec![
            (api_url(), Err(ureq::Error::StatusCode(403).into())),
            (
                format!("https://github.com/{REPOSITORY}/releases/latest/download/update.json"),
                Err(ureq::Error::StatusCode(503).into()),
            ),
        ],
        &key,
        "0.2.4",
    )
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("403") && error.contains("503"), "{error}");
}

#[test]
fn prune_cache_keeps_newer_installers_and_the_latest_handoff() {
    let _locale = crate::test_support::chinese();
    let cache = std::env::temp_dir().join(format!("conduit-update-prune-{}", std::process::id()));
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&cache).unwrap();
    for name in [
        "Conduit-0.3.19-windows-x64-setup.exe",
        "Conduit-0.3.20-windows-x64-setup.exe",
        "Conduit-0.3.21-windows-x64-setup.exe",
        "Conduit-0.3.21-windows-x64-setup.exe.4242.part",
        "unrelated.txt",
    ] {
        fs::write(cache.join(name), b"12345").unwrap();
    }
    for name in ["handoff-1-100", "handoff-2-300", "handoff-3-200"] {
        fs::create_dir_all(cache.join(name).join("backup")).unwrap();
        fs::write(cache.join(name).join("backup").join("conduit.exe"), b"123").unwrap();
    }
    fs::create_dir(cache.join("other")).unwrap();
    let freed = prune_cache(&cache, &semver::Version::new(0, 3, 20));
    let mut left: Vec<_> = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "Conduit-0.3.21-windows-x64-setup.exe",
            "handoff-2-300",
            "other",
            "unrelated.txt"
        ]
    );
    assert_eq!(freed, 5 * 3 + 3 * 2);
    assert_eq!(
        prune_cache(&cache.join("missing"), &semver::Version::new(0, 3, 20)),
        0
    );
    fs::remove_dir_all(&cache).unwrap();
}
