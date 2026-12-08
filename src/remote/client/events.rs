//! Bounded SSE transport. Dropping the subscription closes the queue and stops
//! the worker at its next read (at most 15 seconds on an established connection).
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

mod decoder;
use decoder::Decoder;

#[derive(Debug)]
pub(crate) enum Event {
    Refresh {
        epoch: String,
        revision: String,
    },
    Live {
        epoch: String,
        run: String,
        item: Value,
    },
}

pub(crate) struct Subscription {
    receiver: async_channel::Receiver<Result<Event, Error>>,
    cancelled: Arc<AtomicBool>,
}

impl Subscription {
    pub(crate) async fn recv(&self) -> Result<Event, Error> {
        self.receiver
            .recv()
            .await
            .map_err(|_| Error::Network("Event stream closed.".into()))?
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.receiver.close();
    }
}

// Rapid open/close must not create unbounded blocked network threads. The
// ordinary snapshot path remains available when these slots are occupied.
static WORKERS: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Permit {
    fn acquire() -> Result<Self, Error> {
        if WORKERS.fetch_add(1, Ordering::AcqRel) >= 4 {
            WORKERS.fetch_sub(1, Ordering::AcqRel);
            return Err(Error::Http(429));
        }
        Ok(Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Client {
    pub(crate) fn events(&self, token: String, session: String) -> Result<Subscription, Error> {
        validate_id(&session)?;
        let permit = Permit::acquire()?;
        let (sender, receiver) = async_channel::bounded(8);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let origin = self.config.origin.clone();
        std::thread::Builder::new()
            .name("conduit-remote-events".into())
            .spawn(move || {
                let _permit = permit;
                let result = read_events(&origin, &token, &session, &stop, &sender);
                if !stop.load(Ordering::Acquire) {
                    let error = result
                        .err()
                        .unwrap_or_else(|| Error::Network("Event stream closed.".into()));
                    let _ = sender.send_blocking(Err(error));
                }
            })
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(Subscription {
            receiver,
            cancelled,
        })
    }
}

fn read_events(
    origin: &str,
    token: &str,
    session: &str,
    stop: &AtomicBool,
    sender: &async_channel::Sender<Result<Event, Error>>,
) -> Result<(), Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_resolve(Some(Duration::from_secs(8)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(8)))
        .timeout_per_read(Some(Duration::from_secs(15)))
        .timeout_per_write(Some(Duration::from_secs(8)))
        .build()
        .into();
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let response = agent
        .get(format!("{origin}{API_PATH}/events?session={session}"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "text/event-stream")
        .header("User-Agent", concat!("Conduit/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| Error::Network(e.to_string()))?;
    if response.status() != 200 {
        return Err(Error::Http(response.status().into()));
    }
    if response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("text/event-stream")
    {
        return Err(Error::InvalidResponse);
    }
    let mut reader = response.into_body().into_reader();
    let mut decoder = Decoder::new(session);
    let mut buffer = [0; 4096];
    while !stop.load(Ordering::Acquire) {
        let count = reader
            .read(&mut buffer)
            .map_err(|e| Error::Network(e.to_string()))?;
        if count == 0 || stop.load(Ordering::Acquire) {
            break;
        }
        for byte in &buffer[..count] {
            if let Some(event) = decoder.push(*byte)?
                && sender.send_blocking(Ok(event)).is_err()
            {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn subscription_drop_unblocks_a_full_queue() {
        let (sender, receiver) = async_channel::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let subscription = Subscription {
            receiver,
            cancelled: cancelled.clone(),
        };
        sender
            .send_blocking(Ok(Event::Refresh {
                epoch: "epoch".into(),
                revision: "1".into(),
            }))
            .unwrap();
        let (finished, result) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let failed = sender
                .send_blocking(Ok(Event::Refresh {
                    epoch: "epoch".into(),
                    revision: "2".into(),
                }))
                .is_err();
            finished.send(failed).unwrap();
        });
        drop(subscription);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(result.recv_timeout(Duration::from_secs(2)).unwrap());
        worker.join().unwrap();
    }

    #[test]
    fn stream_checks_http_status_and_content_type_and_never_follows_redirects() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let redirect = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        redirect.set_nonblocking(true).unwrap();
        for status in [401, 429, 302, 200] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let destination = redirect.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    assert!(request.len() < 16384);
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert!(request.contains("authorization: bearer fixture-token\r\n"));
                assert!(!request.contains("cookie:"));
                assert!(request.starts_with("get /api/remote/v1/events?session=42 "));
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: 0\r\nLocation: http://{destination}/\r\nConnection: close\r\n\r\n").unwrap();
            });
            let client = Client::new(HostConfig {
                id: "fixture".into(),
                name: "Fixture".into(),
                origin: format!("http://{address}"),
                transport: Transport::Manual,
                credential_id: "fixture".into(),
            })
            .unwrap();
            let subscription = client.events("fixture-token".into(), "42".into()).unwrap();
            let result = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), subscription.recv())
                    .await
                    .unwrap()
            });
            if status == 200 {
                assert!(matches!(result, Err(Error::InvalidResponse)));
            } else {
                assert!(matches!(result, Err(Error::Http(code)) if code == status));
            }
            drop(subscription);
            server.join().unwrap();
        }
        assert_eq!(
            redirect.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
