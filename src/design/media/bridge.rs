//! Per-turn MCP stdio companion. No global config, project files or provider credentials.
use super::Kind;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

const MAX: u64 = 32 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) enum Action {
    Generate(Kind, String),
    Status(u64),
}
pub(crate) struct Call {
    pub action: Action,
    pub reply: mpsc::Sender<Value>,
}
pub(crate) struct Bridge {
    pub calls: mpsc::Receiver<Call>,
    stop: mpsc::Sender<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

fn action(params: &Value, kinds: &[Kind]) -> Option<Action> {
    let args = params["arguments"].as_object()?;
    if args.len() != 1 {
        return None;
    }
    let kind = match params["name"].as_str()? {
        "generate_image" => Kind::Image,
        "generate_video" => Kind::Video,
        "get_job_status" => return Some(Action::Status(args.get("job_id")?.as_u64()?)),
        _ => return None,
    };
    if !kinds.contains(&kind) {
        return None;
    }
    let prompt = args.get("prompt")?.as_str()?.trim();
    if prompt.is_empty() || prompt.chars().count() > 1000 || prompt.contains('\0') {
        return None;
    }
    Some(Action::Generate(kind, prompt.into()))
}

fn tools(kinds: &[Kind]) -> Value {
    let mut list:Vec<Value>=kinds.iter().map(|kind|json!({
        "name":if *kind==Kind::Image{"generate_image"}else{"generate_video"},
        "description":"Request one generated asset for this design. Requires separate desktop confirmation. Return control to the user while awaiting approval; do not repeat or poll in a loop.",
        "inputSchema":{"type":"object","properties":{"prompt":{"type":"string","minLength":1,"maxLength":1000}},"required":["prompt"],"additionalProperties":false}
    })).collect();
    list.push(json!({"name":"get_job_status","description":"Check a media job from this design conversation. Only published files may be referenced by the page.",
        "inputSchema":{"type":"object","properties":{"job_id":{"type":"integer","minimum":1}},"required":["job_id"],"additionalProperties":false}}));
    json!({"tools":list})
}

fn line(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut buf = Vec::new();
    if input.take(MAX).read_until(b'\n', &mut buf)? == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(serde_json::from_slice(&buf)?))
}

fn serve(
    stream: TcpStream,
    token: &str,
    kinds: &[Kind],
    tx: &mpsc::SyncSender<Call>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut input = BufReader::new(stream);
    let Some(request) = line(&mut input)? else {
        return Ok(());
    };
    if request["token"].as_str() != Some(token) {
        return Ok(());
    }
    if !matches!(
        request["method"].as_str(),
        Some("tools/list" | "tools/call")
    ) {
        return Ok(());
    }
    let result = if request["method"] == "tools/list" {
        tools(kinds)
    } else {
        let result = action(&request["params"], kinds)
            .and_then(|action| {
                let (reply, rx) = mpsc::channel();
                tx.try_send(Call { action, reply }).ok()?;
                rx.recv_timeout(TIMEOUT).ok()
            })
            .unwrap_or_else(|| json!({"error":"Invalid or unavailable design request"}));
        json!({"isError":result.get("error").is_some(),"content":[{"type":"text","text":result.to_string()}]})
    };
    writeln!(input.get_mut(), "{result}")
}

pub(crate) fn start(kinds: Vec<Kind>) -> io::Result<(Bridge, Value)> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut nonce = [0u8; 32];
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            nonce.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(io::ErrorKind::Other.into());
    }
    let token: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let config = json!({"command":crate::workspace_files::display_path(&std::env::current_exe()?),
        "args":["--design-media-stdio",listener.local_addr()?.port().to_string()],"env":{"CONDUIT_DESIGN_BRIDGE":token}});
    let (tx, calls) = mpsc::sync_channel(4);
    let (stop, rx) = mpsc::channel();
    thread::Builder::new()
        .name("design-media".into())
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                rx.recv_timeout(Duration::from_millis(50))
            {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = serve(stream, &token, &kinds, &tx);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            }
        })?;
    Ok((Bridge { calls, stop }, config))
}

pub(crate) fn stdio() -> io::Result<()> {
    let port = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let token =
        std::env::var("CONDUIT_DESIGN_BRIDGE").map_err(|_| io::ErrorKind::PermissionDenied)?;
    let address = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    while let Some(msg) = line(&mut input)? {
        let Some(id) = msg.get("id") else {
            continue;
        };
        let result = match msg["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"conduit_design","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => json!({}),
            Some(method @ ("tools/list" | "tools/call")) => {
                let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
                stream.set_read_timeout(Some(TIMEOUT + Duration::from_secs(3)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                writeln!(
                    stream,
                    "{}",
                    json!({"token":token,"method":method,"params":msg["params"]})
                )?;
                line(&mut BufReader::new(stream))?.ok_or(io::ErrorKind::UnexpectedEof)?
            }
            _ => {
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                )?;
                out.flush()?;
                continue;
            }
        };
        writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_bridge_forwards_only_the_current_turn_and_returns_host_status() {
        let (bridge, config) = start(vec![Kind::Video]).unwrap();
        let port = config["args"][1].as_str().unwrap().parse::<u16>().unwrap();
        let run = move |token: Value| {
            let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            writeln!(stream,"{}",json!({"method":"tools/call","token":token,"params":{"name":"generate_video","arguments":{"prompt":"snow"}}})).unwrap();
            line(&mut BufReader::new(stream)).unwrap()
        };
        assert!(run(json!("wrong")).is_none());
        assert!(bridge.calls.try_recv().is_err());
        let response =
            thread::spawn(move || run(config["env"]["CONDUIT_DESIGN_BRIDGE"].clone()).unwrap());
        let call = bridge.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(call.action,Action::Generate(Kind::Video,prompt) if prompt=="snow"));
        call.reply
            .send(json!({"job_id":7,"status":"approval"}))
            .unwrap();
        let result = response.join().unwrap();
        assert_eq!(result["isError"], false);
        assert_eq!(
            serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap()
                ["job_id"],
            7
        );
    }
    #[test]
    fn media_tools_accept_only_advertised_capabilities_and_fields() {
        let kinds = [Kind::Image];
        let mut params = json!({"name":"generate_image","arguments":{"prompt":"picture"}});
        assert!(matches!(
            action(&params, &kinds),
            Some(Action::Generate(Kind::Image, _))
        ));
        params["arguments"]["project"] = json!(1);
        assert!(action(&params, &kinds).is_none());
        assert!(
            action(
                &json!({"name":"generate_video","arguments":{"prompt":"movie"}}),
                &kinds
            )
            .is_none()
        );
        assert!(!tools(&kinds).to_string().contains("generate_video"));
        assert!(line(&mut io::Cursor::new(vec![b'a'; MAX as usize])).is_err());
    }
}
