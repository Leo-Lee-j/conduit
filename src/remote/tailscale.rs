//! Bounded, cancellable Tailscale CLI integration. Never invokes a shell or resets Serve.
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub(crate) struct Probe {
    pub origin: String,
    pub serving: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub key: &'static str,
    pub detail: String,
}
impl Failure {
    fn new(key: &'static str) -> Self {
        Self {
            key,
            detail: String::new(),
        }
    }
    fn command(error: impl ToString) -> Self {
        Self {
            key: "tailscale_failed",
            detail: error.to_string().chars().take(1500).collect(),
        }
    }
}
pub(crate) enum Event {
    Authorization(String),
    Finished(Result<Probe, Failure>),
}
pub(crate) struct Task {
    pub events: mpsc::Receiver<Event>,
    pub enabling: bool,
    cancelled: Arc<AtomicBool>,
}
impl Task {
    #[cfg(test)]
    pub fn pending(enabling: bool) -> (Self, mpsc::Sender<Event>) {
        let (send, events) = mpsc::channel();
        (
            Self {
                events,
                enabling,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            send,
        )
    }
    pub fn start(enabling: bool) -> std::io::Result<Self> {
        let (send, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancelled.clone();
        std::thread::Builder::new()
            .name("remote-tailscale".into())
            .spawn(move || {
                let result = configure(enabling, &worker_cancel, &send);
                let _ = send.send(Event::Finished(result));
            })?;
        Ok(Self {
            events,
            enabling,
            cancelled,
        })
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn executable() -> Result<PathBuf, Failure> {
    let mut paths = Vec::new();
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(key) {
            paths.push(PathBuf::from(root).join("Tailscale/tailscale.exe"));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path).map(|dir| dir.join("tailscale.exe")));
    }
    paths
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| Failure::new("tailscale_missing"))
}

fn configure(
    enable: bool,
    cancel: &AtomicBool,
    events: &mpsc::Sender<Event>,
) -> Result<Probe, Failure> {
    let exe = executable()?;
    configure_with(enable, |args, timeout| {
        command(&exe, args, cancel, events, timeout)
    })
}

fn configure_with(
    enable: bool,
    mut run: impl FnMut(&[&str], Duration) -> Result<String, Failure>,
) -> Result<Probe, Failure> {
    let status = run(&["status", "--json"], Duration::from_secs(15))?;
    let status: Value = serde_json::from_str(&status).map_err(Failure::command)?;
    if status["BackendState"] != "Running" {
        return Err(Failure::new("tailscale_login"));
    }
    let config = run(&["serve", "status", "--json"], Duration::from_secs(15))?;
    let config: Value = serde_json::from_str(&config).map_err(Failure::command)?;
    let probe = inspect(&status, &config)?;
    if !enable || probe.serving {
        return Ok(probe);
    }
    run(
        &[
            "serve",
            "--bg",
            "--yes",
            "--https=443",
            "http://127.0.0.1:47831",
        ],
        Duration::from_secs(300),
    )?;
    let config = run(&["serve", "status", "--json"], Duration::from_secs(15))?;
    let config = serde_json::from_str(&config).map_err(Failure::command)?;
    let probe = inspect(&status, &config)?;
    if !probe.serving {
        return Err(Failure::new("tailscale_not_ready"));
    }
    Ok(probe)
}

fn inspect(status: &Value, config: &Value) -> Result<Probe, Failure> {
    if status["BackendState"] != "Running" {
        return Err(Failure::new("tailscale_login"));
    }
    let dns = status
        .pointer("/Self/DNSName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('.');
    let origin = format!("https://{dns}");
    let url = url::Url::parse(&origin).map_err(|_| Failure::new("tailscale_dns"))?;
    if !dns.ends_with(".ts.net")
        || url.host_str() != Some(dns)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Failure::new("tailscale_dns"));
    }
    let authority = format!("{dns}:443");
    if config["Foreground"].as_object().is_some_and(|items| {
        items
            .values()
            .any(|item| item["TCP"].get("443").is_some() || item["Web"].get(&authority).is_some())
    }) {
        return Err(Failure::new("tailscale_conflict"));
    }
    if config["AllowFunnel"][&authority].as_bool() == Some(true) {
        return Err(Failure::new("tailscale_conflict"));
    }
    let proxy = config["Web"][&authority]["Handlers"]["/"]["Proxy"].as_str();
    let serving = config["TCP"]["443"]["HTTPS"].as_bool() == Some(true)
        && proxy.is_some_and(|value| value.trim_end_matches('/') == "http://127.0.0.1:47831");
    if !serving && (config["TCP"].get("443").is_some() || config["Web"].get(&authority).is_some()) {
        return Err(Failure::new("tailscale_conflict"));
    }
    Ok(Probe { origin, serving })
}

fn authorization(line: &str) -> Option<String> {
    line.split_whitespace().find_map(|word| {
        let url = url::Url::parse(word).ok()?;
        (url.scheme() == "https"
            && url.host_str() == Some("login.tailscale.com")
            && url.path() == "/f/serve"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url
                .query_pairs()
                .any(|(key, value)| key == "node" && !value.is_empty()))
        .then(|| url.to_string())
    })
}

fn command(
    exe: &PathBuf,
    args: &[&str],
    cancel: &AtomicBool,
    events: &mpsc::Sender<Event>,
    timeout: Duration,
) -> Result<String, Failure> {
    use std::os::windows::process::CommandExt;
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::new("tailscale_cancelled"));
    }
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(Failure::command)?;
    let (send, receive) = mpsc::sync_channel::<(bool, Vec<u8>)>(32);
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    fn pump(
        reader: impl Read + Send + 'static,
        out: bool,
        send: mpsc::SyncSender<(bool, Vec<u8>)>,
    ) {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = Vec::new();
                match reader.by_ref().take(64 * 1024).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if send.send((out, line)).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    pump(stdout, true, send.clone());
    pump(stderr, false, send);
    let started = Instant::now();
    let mut output = String::new();
    let mut errors = String::new();
    let mut approved = None;
    let mut exit = None;
    loop {
        if cancel.load(Ordering::Acquire) || started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::new(if cancel.load(Ordering::Acquire) {
                "tailscale_cancelled"
            } else {
                "tailscale_timeout"
            }));
        }
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok((out, line)) => {
                let line = String::from_utf8_lossy(&line);
                if let Some(url) = authorization(&line) {
                    if approved.as_ref() != Some(&url) {
                        let _ = events.send(Event::Authorization(url.clone()));
                        approved = Some(url);
                    }
                }
                let target = if out { &mut output } else { &mut errors };
                if target.len() + line.len() > 1024 * 1024 {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failure::command("Tailscale output exceeds the limit"));
                }
                target.push_str(&line);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) if exit.is_some() => break,
            _ => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => exit = Some(status),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::command(error));
            }
        }
    }
    if exit.unwrap().success() {
        Ok(output)
    } else {
        Err(Failure::command(if errors.is_empty() {
            output
        } else {
            errors
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn status() -> Value {
        json!({"BackendState":"Running","Self":{"DNSName":"desktop.example.ts.net."}})
    }
    fn config(proxy: &str) -> Value {
        json!({"TCP":{"443":{"HTTPS":true}},"Web":{"desktop.example.ts.net:443":{"Handlers":{"/":{"Proxy":proxy}}}}})
    }
    #[test]
    fn detects_and_reuses_only_the_expected_private_proxy() {
        assert!(!inspect(&status(), &json!({})).unwrap().serving);
        let result = inspect(&status(), &config("http://127.0.0.1:47831")).unwrap();
        assert!(result.serving);
        assert_eq!(result.origin, "https://desktop.example.ts.net");
        assert_eq!(
            inspect(&status(), &config("http://127.0.0.1:3000"))
                .unwrap_err()
                .key,
            "tailscale_conflict"
        );
        let mut public = config("http://127.0.0.1:47831");
        public["AllowFunnel"] = json!({"desktop.example.ts.net:443":true});
        assert!(inspect(&status(), &public).is_err());
        assert!(inspect(&json!({"BackendState":"NeedsLogin"}), &json!({})).is_err());
        assert!(inspect(&json!({"BackendState":"Running","Self":{"DNSName":"desktop.example.ts.net@evil.com"}}), &json!({})).is_err());
    }
    #[test]
    fn approval_links_must_be_exact_tailscale_serve_urls() {
        assert_eq!(
            authorization("  https://login.tailscale.com/f/serve?node=test"),
            Some("https://login.tailscale.com/f/serve?node=test".into())
        );
        for url in [
            "https://login.tailscale.com.evil.com/f/serve?node=test",
            "http://login.tailscale.com/f/serve?node=test",
            "https://login.tailscale.com/f/serve",
            "https://user@login.tailscale.com/f/serve?node=test",
            "https://login.tailscale.com/other?node=test",
        ] {
            assert!(authorization(url).is_none(), "{url}");
        }
    }

    #[test]
    fn setup_reuses_existing_proxy_and_never_mutates_conflicting_services() {
        for (enable, config, expected_calls, error) in [
            (true, config("http://127.0.0.1:47831"), 2, None),
            (false, json!({}), 2, None),
            (
                true,
                config("http://127.0.0.1:3000"),
                2,
                Some("tailscale_conflict"),
            ),
            (
                true,
                json!({"Foreground":{"other":{"TCP":{"443":{"HTTPS":true}}}}}),
                2,
                Some("tailscale_conflict"),
            ),
        ] {
            let mut calls = 0;
            let result = configure_with(enable, |args, _| {
                calls += 1;
                match args {
                    ["status", "--json"] => Ok(status().to_string()),
                    ["serve", "status", "--json"] => Ok(config.to_string()),
                    _ => panic!("Unexpected mutation: {args:?}"),
                }
            });
            assert_eq!(calls, expected_calls);
            assert_eq!(result.err().map(|error| error.key), error);
        }
    }

    #[test]
    fn setup_checks_actual_proxy_after_enabling_and_propagates_failures() {
        for ready in [true, false] {
            let mut calls = Vec::new();
            let result = configure_with(true, |args, _| {
                calls.push(args.join(" "));
                Ok(match calls.len() {
                    1 => status().to_string(),
                    2 => "{}".into(),
                    3 => "Success.".into(),
                    4 => {
                        if ready {
                            config("http://127.0.0.1:47831").to_string()
                        } else {
                            "{}".into()
                        }
                    }
                    _ => unreachable!(),
                })
            });
            assert_eq!(
                calls[2],
                "serve --bg --yes --https=443 http://127.0.0.1:47831"
            );
            assert_eq!(calls[3], "serve status --json");
            assert_eq!(
                result.err().map(|error| error.key),
                if ready {
                    None
                } else {
                    Some("tailscale_not_ready")
                }
            );
        }
        let mut calls = 0;
        let result = configure_with(true, |_, _| {
            calls += 1;
            Err(Failure::new("tailscale_cancelled"))
        });
        assert_eq!(calls, 1);
        assert_eq!(result.unwrap_err().key, "tailscale_cancelled");
    }

    #[test]
    #[ignore = "subprocess fixture, invoked only by command_wait_can_be_cancelled_or_timed_out"]
    fn command_test_child() {
        use std::io::Write;
        println!("https://login.tailscale.com/f/serve?node=fixture");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn command_wait_can_be_cancelled_or_timed_out() {
        let exe = std::env::current_exe().unwrap();
        let args = [
            "--exact",
            "remote::tailscale::tests::command_test_child",
            "--ignored",
            "--nocapture",
        ];
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_exe = exe.clone();
        let worker = std::thread::spawn(move || {
            command(
                &worker_exe,
                &args,
                &worker_cancel,
                &send,
                Duration::from_secs(15),
            )
        });
        let event = receive.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(event, Event::Authorization(_)));
        cancel.store(true, Ordering::Release);
        assert_eq!(
            worker.join().unwrap().unwrap_err().key,
            "tailscale_cancelled"
        );
        let (send, _) = mpsc::channel();
        assert_eq!(
            command(
                &exe,
                &args,
                &AtomicBool::new(false),
                &send,
                Duration::from_millis(250)
            )
            .unwrap_err()
            .key,
            "tailscale_timeout"
        );
    }
}
