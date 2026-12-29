// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

use super::*;
use serde_json::{json, Value};

fn installation() -> Installed {
    Installed {
        tag: "v0.1.0-cuda.1a2b3c4d.20261217".into(),
        solver_profile: Profile::NativeMpi,
        release_build: 41,
    }
}

fn release(tag: &str, profile: &str, build: u64) -> Value {
    let name = archive_name(tag);
    json!({
        "tag_name": tag,
        "prerelease": false,
        "draft": false,
        "published_at": "2026-12-17T10:00:00Z",
        "body": format!("## Notes\r\n<!-- fullmag-desktop-v1 {{\"solver_profile\":\"{profile}\",\"release_build\":{build}}} -->\r\n"),
        "assets": [
            {"name": name, "state": "uploaded", "size": 120, "browser_download_url": download_url(tag)},
            {"name":"SHA256SUMS", "state":"uploaded","size":100}
        ]
    })
}

fn offer(values: Vec<Value>) -> Option<String> {
    newest_compatible(&installation(), &values)
}

#[test]
fn accepts_an_official_installed_manifest_only_on_its_own_platform() {
    let mut value = json!({
        "tag":"v0.1.0-20261217-090000", "product":"fullmag", "repository":REPOSITORY,
        "release_build":42, "solver_profile":"native-mpi", "platform":PLATFORM,
        "files_sha256":{"bin/fullmag":"abc"}
    });
    let utf8_bom = format!("\u{feff}{value}");
    let parsed = parse_installation(utf8_bom.as_bytes()).unwrap();
    assert_eq!(parsed.tag, "v0.1.0-20261217-090000");
    assert_eq!(parsed.version(), "0.1.0-20261217-090000");
    assert_eq!(
        Installed {
            tag: "1.2.3".into(),
            ..installation()
        }
        .version(),
        "1.2.3"
    );
    for (field, invalid) in [
        ("platform", json!("other")),
        ("product", json!("example")),
        ("tag", json!("v1.2.3/../../other")),
        ("solver_profile", json!("native-check")),
        ("repository", json!("another/fullmag")),
        ("release_build", json!(0)),
    ] {
        let previous = value[field].take();
        value[field] = invalid;
        assert!(
            parse_installation(value.to_string().as_bytes()).is_none(),
            "{field}"
        );
        value[field] = previous;
    }
    value.as_object_mut().unwrap().remove("solver_profile");
    assert!(parse_installation(value.to_string().as_bytes()).is_none());
}

#[test]
fn ignores_other_editions_and_orders_numeric_versions_before_build_numbers() {
    let answer = offer(vec![
        release("v0.1.1", "native-mpi", 58),
        release("v0.10.0", "native-mpi", 52),
        release("v0.2.0", "native-mpi", 61),
        release("v1.0.0", "native", 63),
        release("v2.0.0", "reference", 64),
    ]);
    assert_eq!(answer.as_deref(), Some("v0.10.0"));
    let later = "v0.1.0-20261218-093000";
    assert_eq!(
        offer(vec![release(later, "native-mpi", 42)]).as_deref(),
        Some(later)
    );
    for (tag, number) in [
        ("v0.0.9", 55),
        ("v0.1.0", 40),
        ("v0.1.0", 41),
        ("v0.1.0-cuda.1a2b3c4d.20261217", 43),
        ("v1.2.3-", 61),
        ("v1.2.3.", 61),
        ("v1.2.3-label_name", 61),
        ("file:///tmp/other", 61),
        ("v1.2.3&run", 62),
        ("v1.2.3..zip", 63),
    ] {
        assert_eq!(
            offer(vec![release(tag, "native-mpi", number)]),
            None,
            "{tag}"
        );
    }
}

#[test]
fn rejects_prereleases_incomplete_uploads_untrusted_urls_and_ambiguous_metadata() {
    let candidate = release("v0.1.1", "native-mpi", 42);
    for (pointer, replacement) in [
        ("/draft", json!(true)),
        ("/prerelease", json!(true)),
        ("/published_at", Value::Null),
        ("/body", json!("Historical release")),
        (
            "/body",
            json!(candidate["body"].as_str().unwrap().repeat(2)),
        ),
        ("/assets/0/state", json!("starter")),
        ("/assets/0/size", json!(0)),
        ("/assets/0/name", json!("fullmag-other.zip")),
        (
            "/assets/0/browser_download_url",
            json!("https://example.org/foreign.zip"),
        ),
        ("/assets/1/name", json!("other")),
    ] {
        let mut bad = candidate.clone();
        *bad.pointer_mut(pointer).unwrap() = replacement;
        assert_eq!(offer(vec![bad]), None, "{pointer}");
    }
}

#[test]
fn disabled_background_checks_do_no_io_and_manual_checks_must_match_the_offer() {
    let mut cache = Cache::default();
    let installed = installation();
    let latest = "v0.2.1";
    assert_eq!(
        cache.check(&installed, false, false, || panic!(
            "unexpected network call"
        )),
        Status::Idle
    );
    let status = cache.check(&installed, false, true, || {
        Ok(vec![release(latest, "native-mpi", 50)])
    });
    assert_eq!(
        status,
        Status::Available {
            version: latest.to_string()
        }
    );
    assert!(cache.offered_download("v0.2.2").is_err());
    assert!(cache.offered_download("https://example.org/").is_err());
    assert_eq!(
        cache.offered_download(latest).unwrap(),
        download_url(latest)
    );
    assert_eq!(
        cache.check(&installed, true, false, || panic!(
            "duplicate background request"
        )),
        status
    );
}

#[test]
fn transport_failure_never_claims_to_be_current_and_retry_can_recover() {
    let mut cache = Cache::default();
    let installed = installation();
    assert_eq!(
        cache.check(&installed, true, false, || Err(())),
        Status::Unavailable
    );
    assert_eq!(
        cache.check(&installed, true, true, || Ok(vec![])),
        Status::Current
    );
    assert!(cache.offered_download("v1.0.0").is_err());
}

#[test]
fn bounds_metadata_and_accepts_no_renderer_supplied_url() {
    assert_eq!(read_limited("abc".as_bytes(), 3).unwrap(), b"abc");
    assert!(read_limited("abcd".as_bytes(), 3).is_err());
    for invalid in [
        json!({"kind":"download", "version":"v1.0.0", "url":"https://example.org/"}),
        json!({"kind":"configure", "enabled":"true"}),
        json!({"kind":"install"}),
    ] {
        assert!(serde_json::from_value::<Request>(invalid).is_err());
    }
    let report = Report {
        installed: "v1.0.0",
        platform: PLATFORM,
        solver_profile: Profile::NativeMpi,
        automatic: true,
        status: Status::Available {
            version: "v1.0.1".into(),
        },
    };
    assert_eq!(
        serde_json::to_value(report).unwrap(),
        json!({
            "installed":"v1.0.0", "platform":PLATFORM, "solver_profile":"native-mpi",
            "automatic":true, "status":"available", "version":"v1.0.1",
        })
    );
}

#[test]
fn finds_the_matching_edition_on_another_page_and_never_treats_truncation_as_current() {
    let app = installation();
    let data = release_pages(&app, |page| match page {
        1 => Ok((vec![release("v2.0.0", "reference", 45); 50], true)),
        2 => Ok((vec![release("v0.2.0", "native-mpi", 44)], false)),
        _ => panic!("read past the last page"),
    })
    .unwrap();
    assert_eq!(offer(data).as_deref(), Some("v0.2.0"));
    let mut calls = 0;
    assert!(release_pages(&app, |_| {
        calls += 1;
        Ok((vec![release("v2.0.0", "reference", 45)], true))
    })
    .is_err());
    assert_eq!(calls, MAX_PAGES);
    assert!(release_pages(&app, |page| if page == 1 {
        Ok((vec![], true))
    } else {
        Err(())
    })
    .is_err());
}

#[test]
fn reopening_the_same_archive_reuses_recent_checks_but_never_trusts_a_saved_download() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let app = installation();
    let start = || WorkspaceHost::at(path.clone());
    let mut cache = Cache::default();
    assert_eq!(
        cache.check_workspace(&start(), None, &app, true, false, || Ok(vec![])),
        Status::Current
    );
    let mut reopened = Cache::default();
    assert_eq!(
        reopened.check_workspace(&start(), None, &app, true, false, || panic!(
            "duplicate check"
        )),
        Status::Current
    );
    let other = Installed {
        release_build: 42,
        ..installation()
    };
    assert_eq!(
        Cache::default().check_workspace(&start(), None, &other, true, false, || Err(())),
        Status::Unavailable
    );
    assert_eq!(
        Cache::default().check_workspace(&start(), None, &other, true, false, || panic!(
            "missing backoff"
        )),
        Status::Unavailable
    );
    let offered = reopened.check_workspace(&start(), None, &app, true, true, || {
        Ok(vec![release("v2.0.0", "native-mpi", 44)])
    });
    assert_eq!(
        offered,
        Status::Available {
            version: "v2.0.0".to_string()
        }
    );
    let mut cold = Cache::default();
    assert_eq!(
        cold.check_workspace(&start(), None, &app, false, false, || panic!("disabled")),
        Status::Idle
    );
    assert!(cold.offered_download("v2.0.0").is_err());
    assert_eq!(
        cold.check_workspace(&start(), None, &app, true, false, || Ok(vec![])),
        Status::Current
    );
    let stale = SystemTime::now() - Duration::from_secs(7 * 3600);
    cold.last = Some((stale, Status::Current));
    assert_eq!(
        cold.check(&app, true, false, || Err(())),
        Status::Unavailable
    );
    cold.last = Some((
        SystemTime::now() + Duration::from_secs(20),
        Status::Unavailable,
    ));
    assert_eq!(
        cold.check(&app, true, false, || Ok(vec![])),
        Status::Current
    );
}

#[test]
fn changing_background_checks_keeps_telemetry_separate_and_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    {
        let workspace = WorkspaceHost::at(path.clone());
        assert!(automatic(&workspace, None, None).unwrap());
        assert!(!automatic(&workspace, None, Some(false)).unwrap());
    }
    let reopened = WorkspaceHost::at(path);
    assert!(!automatic(&reopened, None, None).unwrap());
    reopened
        .with(None, |db, _| {
            assert!(db.get_kv("telemetry.enabled").unwrap().is_none());
            Ok(())
        })
        .unwrap();
}
