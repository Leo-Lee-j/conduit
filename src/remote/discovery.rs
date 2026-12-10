//! LAN-only host discovery. Replies contain connection details, never pairing secrets.
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const DISCOVERY_PORT: u16 = 47832;
const PROBE: &[u8] = b"CONDUIT_DISCOVER\x01";
const RESPONSE_PREFIX: &[u8] = b"CONDUIT_HOST\x01";
const MAX_PACKET: usize = 256;
const MAX_HOSTS: usize = 64;
const SCAN_WINDOW: Duration = Duration::from_millis(1400);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiscoveredHost {
    pub(crate) name: String,
    pub(crate) origin: String,
    pub(crate) expires_at: Instant,
}

pub(crate) struct Responder {
    stopping: Arc<AtomicBool>,
}

impl Responder {
    pub(crate) fn start(address: Ipv4Addr, tcp_port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT))?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let stopping = Arc::new(AtomicBool::new(false));
        let thread_stopping = stopping.clone();
        let name = machine_name();
        thread::Builder::new()
            .name("conduit-lan-discovery".into())
            .spawn(move || {
                let mut packet = [0; MAX_PACKET + 1];
                while !thread_stopping.load(Ordering::Acquire) {
                    match socket.recv_from(&mut packet) {
                        Ok((length, source)) => {
                            if !thread_stopping.load(Ordering::Acquire) {
                                if let Some(response) = response_for_probe(
                                    source,
                                    &packet[..length],
                                    &name,
                                    address,
                                    tcp_port,
                                ) {
                                    let _ = socket.send_to(&response, source);
                                }
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self { stopping })
    }

    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn scan_lan() -> io::Result<Vec<DiscoveredHost>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    socket.send_to(PROBE, (Ipv4Addr::BROADCAST, DISCOVERY_PORT))?;

    let deadline = Instant::now() + SCAN_WINDOW;
    let mut hosts = BTreeMap::new();
    let mut packet = [0; MAX_PACKET + 1];
    while Instant::now() < deadline {
        match socket.recv_from(&mut packet) {
            Ok((length, source)) => {
                if let Some(host) = parse_response(source, &packet[..length])
                    && (hosts.contains_key(&host.origin) || hosts.len() < MAX_HOSTS)
                {
                    hosts.insert(host.origin.clone(), host);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(hosts.into_values().collect())
}

fn response_for_probe(
    source: SocketAddr,
    packet: &[u8],
    name: &str,
    address: Ipv4Addr,
    tcp_port: u16,
) -> Option<Vec<u8>> {
    let SocketAddr::V4(source) = source else {
        return None;
    };
    if !source.ip().is_private() || packet != PROBE {
        return None;
    }
    encode_response(address, name, tcp_port)
}

fn encode_response(address: Ipv4Addr, name: &str, tcp_port: u16) -> Option<Vec<u8>> {
    if !address.is_private()
        || tcp_port == 0
        || name.trim() != name
        || name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || RESPONSE_PREFIX.len() + 2 + 4 + name.len() > MAX_PACKET
    {
        return None;
    }
    let mut response = Vec::with_capacity(RESPONSE_PREFIX.len() + 2 + 4 + name.len());
    response.extend_from_slice(RESPONSE_PREFIX);
    response.extend_from_slice(&tcp_port.to_be_bytes());
    response.extend_from_slice(&address.octets());
    response.extend_from_slice(name.as_bytes());
    Some(response)
}

fn parse_response(source: SocketAddr, packet: &[u8]) -> Option<DiscoveredHost> {
    let SocketAddr::V4(source) = source else {
        return None;
    };
    if !source.ip().is_private()
        || source.port() != DISCOVERY_PORT
        || packet.len() > MAX_PACKET
        || !packet.starts_with(RESPONSE_PREFIX)
        || packet.len() <= RESPONSE_PREFIX.len() + 2 + 4
    {
        return None;
    }
    let port_offset = RESPONSE_PREFIX.len();
    let tcp_port = u16::from_be_bytes([packet[port_offset], packet[port_offset + 1]]);
    if tcp_port != super::PORT {
        return None;
    }
    let address_offset = port_offset + 2;
    let address = Ipv4Addr::new(
        packet[address_offset],
        packet[address_offset + 1],
        packet[address_offset + 2],
        packet[address_offset + 3],
    );
    if !address.is_private() {
        return None;
    }
    let name = std::str::from_utf8(&packet[address_offset + 4..]).ok()?;
    if name.trim() != name
        || name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(DiscoveredHost {
        name: name.to_owned(),
        origin: format!("http://{address}:{tcp_port}"),
        expires_at: Instant::now() + Duration::from_secs(15),
    })
}

fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| {
            !name.is_empty()
                && name.chars().count() <= 80
                && name.len() <= MAX_PACKET - RESPONSE_PREFIX.len() - 6
                && !name.chars().any(char::is_control)
        })
        .unwrap_or_else(|| "Conduit".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_returns_only_bounded_lan_connection_information() {
        let source = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 51000));
        let address = Ipv4Addr::new(192, 168, 1, 10);
        let response = response_for_probe(source, PROBE, "Office PC", address, super::super::PORT)
            .expect("private LAN probes receive a reply");
        let host = parse_response(
            SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(192, 168, 1, 10),
                DISCOVERY_PORT,
            )),
            &response,
        )
        .expect("valid response is listed");
        assert_eq!(host.name, "Office PC");
        assert_eq!(
            host.origin,
            format!("http://{address}:{}", super::super::PORT)
        );
        assert!(!String::from_utf8_lossy(&response).contains("pair"));
        assert!(!String::from_utf8_lossy(&response).contains("secret"));
    }

    #[test]
    fn discovery_rejects_invalid_probes_sources_and_responses() {
        let lan_source = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 2), 51000));
        let public_source = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 8), 51000));
        let address = Ipv4Addr::new(10, 0, 0, 5);
        assert!(
            response_for_probe(lan_source, b"wrong", "PC", address, super::super::PORT).is_none()
        );
        assert!(
            response_for_probe(public_source, PROBE, "PC", address, super::super::PORT).is_none()
        );
        assert!(encode_response(address, "bad\nname", super::super::PORT).is_none());

        let response = encode_response(address, "PC", super::super::PORT).unwrap();
        let valid_host = SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(10, 0, 0, 5),
            DISCOVERY_PORT,
        ));
        assert!(parse_response(public_source, &response).is_none());
        assert!(
            parse_response(
                SocketAddr::V4(SocketAddrV4::new(
                    Ipv4Addr::new(10, 0, 0, 5),
                    DISCOVERY_PORT + 1
                )),
                &response,
            )
            .is_none()
        );
        assert!(parse_response(valid_host, b"CONDUIT_HOST\x02\x00\x00PC").is_none());
        assert!(parse_response(valid_host, &response[..RESPONSE_PREFIX.len() + 2 + 4],).is_none());
        assert!(encode_response(address, &"x".repeat(MAX_PACKET), super::super::PORT).is_none());
    }
}
