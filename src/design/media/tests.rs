use super::*;
use crate::design::{DesignProject, storage};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Cursor, Read, Write},
    net::TcpListener,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn fixture() -> (DesignProject, State, PathBuf) {
    let mut project = DesignProject {
        id: 1,
        task_id: 3,
        workspace: "D:/source".into(),
        design_session: Some(2),
        ..Default::default()
    };
    storage::assign(&mut project);
    let data = std::env::temp_dir().join(format!(
        "conduit-media-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let route = Route {
        name: "local".into(),
        model: "fixture".into(),
        base: "https://example.org/v1".into(),
        revision: 1,
        ..Default::default()
    };
    (
        project,
        State {
            image: Some(route.clone()),
            video: Some(route),
            sequence: 1,
            ..Default::default()
        },
        data,
    )
}

#[test]
fn media_policy_deduplicates_turns_and_recovers_without_submitting() {
    let (mut project, mut state, data) = fixture();
    assert_eq!(
        state.policy(2).permission(),
        PermissionLevel::WorkspaceWrite
    );
    state.policies.entry(2).or_default().block_image = true;
    assert!(
        state
            .request(&project, &data, 2, "turn", Kind::Image, "x")
            .is_none()
    );
    let id = state
        .request(&project, &data, 2, "turn", Kind::Video, "x")
        .unwrap();
    assert_eq!(
        state.request(&project, &data, 2, "turn", Kind::Video, " x "),
        Some(id)
    );
    assert_eq!(state.jobs.len(), 1);
    state.policies.get_mut(&2).unwrap().read_only = true;
    assert!(
        state
            .request(&project, &data, 2, "next", Kind::Video, "x")
            .is_none()
    );
    assert_eq!(state.policy(2).permission(), PermissionLevel::ReadOnly);
    assert!(state.jobs[0].matches_board(&project, &data));
    project.entry = Some("other.html".into());
    assert!(!state.jobs[0].matches_board(&project, &data));
    state.jobs[0].stage = Stage::Submitting;
    state.recover();
    assert_eq!(state.jobs[0].stage, Stage::Uncertain);
    state.jobs[0].stage = Stage::Polling;
    state.jobs[0].external_id = Some("video1".into());
    state.recover();
    assert_eq!(state.jobs[0].stage, Stage::Paused);
    assert_eq!(state.jobs[0].external_id.as_deref(), Some("video1"));
}

#[test]
fn media_created_before_first_html_discovery_keeps_its_board() {
    let (mut project, mut state, data) = fixture();
    let working = project.working_directory(&data).unwrap();
    fs::create_dir_all(&working).unwrap();
    state
        .request(&project, &data, 2, "turn", Kind::Image, "dawn")
        .unwrap();
    fs::write(working.join("index.html"), "<body></body>").unwrap();
    let paths = storage::discover(&project, &data).unwrap();
    project.append_artboards(&paths).unwrap();
    assert!(state.jobs[0].matches_board(&project, &data));
    let _ = fs::remove_dir_all(data);
}

#[cfg(windows)]
#[test]
fn media_discovery_preserves_board_with_different_path_casing() {
    let (mut project, mut state, data) = fixture();
    let data = data.join("MixedCase");
    let working = project.working_directory(&data).unwrap();
    fs::create_dir_all(&working).unwrap();
    let alternate_data = PathBuf::from(data.to_str().unwrap().to_ascii_uppercase());
    state
        .request(&project, &alternate_data, 2, "turn", Kind::Image, "dawn")
        .unwrap();
    fs::write(working.join("index.html"), "<body></body>").unwrap();
    let paths = storage::discover(&project, &alternate_data).unwrap();
    project.append_artboards(&paths).unwrap();
    assert!(state.jobs[0].matches_board(&project, &alternate_data));
    let other = working.join("other");
    fs::create_dir_all(&other).unwrap();
    project.source_root = Some(other);
    assert!(!state.jobs[0].matches_board(&project, &alternate_data));
    let _ = fs::remove_dir_all(data.parent().unwrap());
}

#[test]
fn media_route_has_no_inline_credentials_or_insecure_remote_http() {
    let (_, state, _) = fixture();
    let mut r = state.image.unwrap();
    for url in [
        "http://example.org",
        "https://key@example.org/v1",
        "https://example.org?token=bad",
        "file:///C:/tmp",
        "https://a/#b",
    ] {
        r.base = url.into();
        assert!(!r.validate());
    }
    for url in ["http://127.0.0.1:8090/v1", "https://api.example.org/v1"] {
        r.base = url.into();
        assert!(r.validate());
    }
}

fn server(responses: Vec<Value>) -> (String, std::thread::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for response in responses {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = BufReader::new(stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                assert_ne!(input.read_line(&mut header).unwrap(), 0);
                if header == "\r\n" {
                    break;
                }
                if let Some(len) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = len.trim().parse().unwrap();
                }
            }
            let mut data = vec![0; length];
            input.read_exact(&mut data).unwrap();
            requests.push((line, serde_json::from_slice(&data).unwrap_or_default()));
            let body = response.to_string();
            write!(input.get_mut(),"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        requests
    });
    (base, worker)
}

#[test]
fn media_image_requires_approval_and_publishes_a_verified_copy_once() {
    let (project, mut state, data) = fixture();
    let working = project.working_directory(&data).unwrap();
    fs::create_dir_all(&working).unwrap();
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let (base, worker) = server(vec![
        json!({"data":[{"b64_json":STANDARD.encode(png.get_ref())}]}),
    ]);
    state.image.as_mut().unwrap().base = base;
    state
        .request(&project, &data, 2, "turn", Kind::Image, "mountain")
        .unwrap();
    let route = state.image.unwrap();
    let job = &mut state.jobs[0];
    assert!(matches!(
        execute(&route, job, &working),
        Outcome::Failed(None)
    ));
    job.stage = Stage::Submitting;
    let Outcome::Ready(asset) = execute(&route, job, &working) else {
        panic!("fixture image rejected");
    };
    let req = worker.join().unwrap();
    assert!(req[0].0.starts_with("POST /v1/images/generations "));
    assert_eq!(
        req[0].1,
        json!({"model":"fixture","prompt":"mountain","n":1})
    );
    job.asset = Some(asset);
    job.stage = Stage::Ready;
    assert!(publish(&working, job).is_some());
    let file = working.join(job.filename().unwrap());
    assert_eq!(&fs::read(&file).unwrap(), png.get_ref());
    fs::write(&file, b"mine").unwrap();
    assert!(publish(&working, job).is_none());
    assert_eq!(fs::read(&file).unwrap(), b"mine");
    job.entry = "../bad.html".into();
    assert!(publish(&working, job).is_none());
    let _ = fs::remove_dir_all(data);
}

#[test]
fn media_video_resume_only_issues_get() {
    let (project, mut state, data) = fixture();
    let (base, worker) = server(vec![
        json!({"id":"task-1"}),
        json!({"status":"RUNNING"}),
        json!({"status":"FAILED"}),
    ]);
    state.video.as_mut().unwrap().base = base;
    state
        .request(&project, &data, 2, "turn", Kind::Video, "mist")
        .unwrap();
    let route = state.video.unwrap();
    let job = &mut state.jobs[0];
    job.stage = Stage::Submitting;
    let Outcome::Submitted(id) = execute(&route, job, &data) else {
        panic!()
    };
    job.external_id = Some(id);
    job.stage = Stage::Polling;
    assert!(matches!(execute(&route, job, &data), Outcome::Pending));
    assert!(matches!(execute(&route, job, &data), Outcome::Failed(None)));
    let requests = worker.join().unwrap();
    assert!(requests[0].0.starts_with("POST /v1/text_to_video "));
    assert_eq!(requests[0].1["duration"], 5);
    assert!(
        requests[1..]
            .iter()
            .all(|(line, _)| line.starts_with("GET /v1/tasks/task-1 "))
    );
}

#[test]
fn media_completed_video_downloads_without_api_headers_and_publishes() {
    // Minimal box fixture for container validation, not a playable video.
    const VIDEO: &[u8] = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x10moov\0\0\0\x08free\0\0\0\x09mdatx";
    let (project, mut state, data) = fixture();
    let working = project.working_directory(&data).unwrap();
    fs::create_dir_all(&working).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let route = state.video.as_mut().unwrap();
    route.base = format!("{origin}/v1");
    route.protected_key = Some(crate::providers::credentials::protect("test-only").unwrap());
    state
        .request(&project, &data, 2, "turn", Kind::Video, "waves")
        .unwrap();
    let job = &mut state.jobs[0];
    job.external_id = Some("task-2".into());
    job.stage = Stage::Polling;
    assert!(assets::store(&working, job, &VIDEO[..VIDEO.len() - 1]).is_none());
    let worker = std::thread::spawn(move || {
        let json =
            json!({"status":"SUCCEEDED","output":[format!("{origin}/clip.mp4?sig=temporary")]})
                .to_string();
        for (path, body, authorized) in [
            ("/v1/tasks/task-2", json.as_bytes(), true),
            ("/clip.mp4?sig=temporary", VIDEO, false),
        ] {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = BufReader::new(stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert!(line.starts_with(&format!("GET {path} ")));
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(input.read_line(&mut headers).unwrap(), 0);
            }
            let headers = headers.to_ascii_lowercase();
            assert_eq!(headers.contains("authorization:"), authorized);
            assert_eq!(headers.contains("x-runway-version:"), authorized);
            write!(
                input.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            input.get_mut().write_all(body).unwrap();
        }
    });
    let Outcome::Ready(asset) = execute(state.video.as_ref().unwrap(), job, &working) else {
        panic!("completed video not stored");
    };
    worker.join().unwrap();
    job.asset = Some(asset);
    job.stage = Stage::Ready;
    assert!(
        !serde_json::to_string(job)
            .unwrap()
            .contains("sig=temporary")
    );
    assert!(publish(&working, job).is_some());
    assert_eq!(
        fs::read(working.join(job.filename().unwrap())).unwrap(),
        VIDEO
    );
    let _ = fs::remove_dir_all(data);
}
