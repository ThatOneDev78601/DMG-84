//! Linking two computers over the internet.
//!
//! Uses [iroh](https://iroh.computer): encrypted QUIC connections that go directly between
//! the two computers when their routers allow it, and through a public relay server when
//! not. There is no server of our own to run.
//!
//! The host's short room code is stretched with Argon2 into the host's network key and a
//! password. The guest derives the same two values, so it knows which key to look up, can
//! tell the real host from an impostor, and can prove it was given the code.

use std::future::Future;
use std::time::Duration;

use iroh::endpoint::{presets, Connection, RecvStream, SendStream};
use iroh::{Endpoint, EndpointAddr, SecretKey};
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, sleep, timeout, Instant, MissedTickBehavior};

use crate::arq::{Arq, RESEND};
use crate::cable::{DeviceEnd, LinkPort, PortEvent};
use crate::{Error, Result};

const ALPN: &[u8] = b"tiboy-link/1";
const CODE_LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;
const SETUP_TIME: Duration = Duration::from_secs(10);
/// How often packets go out while nothing else is being sent, to notice a dead connection.
const PING_EVERY: Duration = Duration::from_secs(1);
const DEAD_AFTER: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomCode(String);

impl RoomCode {
    pub fn random() -> RoomCode {
        let mut rng = rand::rng();
        RoomCode((0..CODE_LEN).map(|_| CODE_LETTERS[rng.random_range(0..32)] as char).collect())
    }

    /// Accepts lower case, spaces and dashes.
    pub fn parse(text: &str) -> Result<RoomCode> {
        let code: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if code.len() != CODE_LEN || !code.bytes().all(|b| CODE_LETTERS.contains(&b)) {
            return Err(Error::Online(
                "a room code has 8 letters and numbers, like K7QM-2XPR. It never uses I, O, 0 or 1"
                    .into(),
            ));
        }
        Ok(RoomCode(code))
    }

    fn keys(&self) -> (SecretKey, [u8; 32]) {
        let mut out = [0u8; 64];
        argon2::Argon2::default()
            .hash_password_into(self.0.as_bytes(), b"tiboy-link room v1", &mut out)
            .expect("constant parameters are valid");
        let (key, password) = out.split_at(32);
        (SecretKey::from_bytes(key.try_into().unwrap()), password.try_into().unwrap())
    }
}

impl std::fmt::Display for RoomCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", &self.0[..4], &self.0[4..])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Host,
    Guest,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", tag = "phase", content = "detail")]
pub enum Phase {
    Starting,
    /// Host: nobody has joined yet. Guest: the host has not been found yet.
    Waiting,
    Connected,
    /// The friend dropped out; still trying to get them back.
    Reconnecting,
    Failed(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineStatus {
    #[serde(flatten)]
    pub phase: Phase,
    pub friend: Option<String>,
    pub rtt_ms: Option<f64>,
    /// False when traffic takes the slower way through a relay server.
    pub direct: Option<bool>,
}

/// A running online session. Dropping it leaves the room.
pub struct Session {
    pub role: Role,
    pub code: RoomCode,
    pub status: watch::Receiver<OnlineStatus>,
    /// A new port each time the friend connects.
    pub ports: mpsc::UnboundedReceiver<LinkPort>,
    _stop: mpsc::Sender<()>,
}

#[derive(Serialize, Deserialize)]
struct Hello {
    password: [u8; 32],
    name: String,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Welcome { name: String },
    Full,
    WrongCode,
}

pub fn start(role: Role, code: RoomCode, my_name: String) -> Session {
    start_with(role, code, my_name, || Endpoint::builder(presets::N0))
}

/// Like [`start`], with the network configuration supplied by the caller (tests).
pub fn start_with(
    role: Role,
    code: RoomCode,
    my_name: String,
    builder: impl FnOnce() -> iroh::endpoint::Builder + Send + 'static,
) -> Session {
    let (status_tx, status) = watch::channel(OnlineStatus {
        phase: Phase::Starting,
        friend: None,
        rtt_ms: None,
        direct: None,
    });
    let (ports_tx, ports) = mpsc::unbounded_channel();
    let (stop_tx, mut stop_rx) = mpsc::channel(1);
    let task_code = code.clone();
    let my_name: String = my_name.trim().chars().take(16).collect();
    tokio::spawn(async move {
        let (key, password) = tokio::task::spawn_blocking(move || task_code.keys())
            .await
            .expect("key derivation does not panic");
        let room = Room { password, my_name, status: status_tx, ports: ports_tx };
        let mut builder = builder().alpns(vec![ALPN.to_vec()]);
        let host_id = key.public();
        if role == Role::Host {
            builder = builder.secret_key(key);
        }
        let endpoint = match builder.bind().await {
            Ok(ep) => ep,
            Err(e) => {
                return room.phase(Phase::Failed(format!("could not open a network connection: {e}")))
            }
        };
        tokio::select! {
            _ = stop_rx.recv() => {}
            _ = async {
                match role {
                    Role::Host => room.host(&endpoint).await,
                    Role::Guest => room.join(&endpoint, host_id.into()).await,
                }
            } => {}
        }
        let _ = timeout(Duration::from_secs(3), endpoint.close()).await;
    });
    Session { role, code, status, ports, _stop: stop_tx }
}

struct Room {
    password: [u8; 32],
    my_name: String,
    status: watch::Sender<OnlineStatus>,
    ports: mpsc::UnboundedSender<LinkPort>,
}

impl Room {
    fn phase(&self, phase: Phase) {
        self.status.send_modify(|s| {
            if phase != Phase::Connected {
                s.rtt_ms = None;
                s.direct = None;
            }
            s.phase = phase;
        });
    }

    async fn host(&self, endpoint: &Endpoint) {
        self.phase(Phase::Waiting);
        // Accepting runs next to the current game, so a second visitor gets told the room is
        // full and a friend who lost their connection can take their place back.
        let (joined_tx, mut joined) = mpsc::channel::<Visitor>(4);
        let accept = async {
            while let Some(incoming) = endpoint.accept().await {
                let tx = joined_tx.clone();
                let password = self.password;
                tokio::spawn(async move {
                    if let Ok(Some(v)) = timeout(SETUP_TIME, greet(incoming, password)).await {
                        let _ = tx.send(v).await;
                    }
                });
            }
        };
        let play = async {
            let mut next = joined.recv().await;
            while let Some(mut visitor) = next.take() {
                if !visitor.answer(&Answer::Welcome { name: self.my_name.clone() }).await {
                    next = joined.recv().await;
                    continue;
                }
                let id = visitor.conn.remote_id();
                let conn = visitor.conn.clone();
                let session = self.play(visitor.conn, visitor.name);
                tokio::pin!(session);
                loop {
                    tokio::select! {
                        _ = &mut session => break,
                        v = joined.recv() => match v {
                            Some(v) if v.conn.remote_id() == id => {
                                conn.close(0u32.into(), b"replaced");
                                next = Some(v);
                                break;
                            }
                            Some(mut v) => {
                                tokio::spawn(async move { v.answer(&Answer::Full).await });
                            }
                            None => return,
                        }
                    }
                }
                if next.is_none() {
                    self.phase(Phase::Reconnecting);
                    next = joined.recv().await;
                }
            }
        };
        tokio::join!(accept, play);
    }

    async fn join(&self, endpoint: &Endpoint, host: EndpointAddr) {
        self.phase(Phase::Waiting);
        loop {
            match timeout(Duration::from_secs(20), self.knock(endpoint, host.clone())).await {
                Ok(Ok((conn, name))) => {
                    self.play(conn, name).await;
                    self.phase(Phase::Reconnecting);
                }
                Ok(Err(Some(refusal))) => return self.phase(Phase::Failed(refusal)),
                // The host is not online yet, or the network hiccuped. Keep knocking.
                Ok(Err(None)) | Err(_) => {}
            }
            sleep(Duration::from_secs(2)).await;
        }
    }

    async fn knock(
        &self,
        endpoint: &Endpoint,
        host: EndpointAddr,
    ) -> std::result::Result<(Connection, String), Option<String>> {
        let conn = endpoint.connect(host, ALPN).await.map_err(|e| {
            tracing::debug!("connect: {e:#}");
            None
        })?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|_| None)?;
        let hello = Hello { password: self.password, name: self.my_name.clone() };
        write_message(&mut send, &hello).await.ok_or(None)?;
        match read_message(&mut recv).await.ok_or(None)? {
            Answer::Welcome { name } => Ok((conn, clean_name(&name))),
            Answer::Full => Err(Some("someone else is already in that room".into())),
            Answer::WrongCode => Err(Some("the host did not accept that code".into())),
        }
    }

    /// Carry frames until the connection ends.
    async fn play(&self, conn: Connection, friend: String) {
        self.status.send_modify(|s| s.friend = Some(friend));
        let (port, device) = LinkPort::pair();
        if self.ports.send(port).is_err() {
            return;
        }
        self.phase(Phase::Connected);
        let watch_path = async {
            let mut tick = interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                let path = conn
                    .paths()
                    .iter()
                    .find(|p| p.is_selected())
                    .map(|p| (p.rtt().as_secs_f64() * 1000.0, p.is_ip()));
                if let Some((rtt, direct)) = path {
                    self.status.send_modify(|s| {
                        s.rtt_ms = Some(rtt);
                        s.direct = Some(direct);
                    });
                }
            }
        };
        tokio::select! {
            _ = carry(&conn, device) => {}
            _ = watch_path => {}
        }
        conn.close(0u32.into(), b"done");
    }
}

struct Visitor {
    conn: Connection,
    send: SendStream,
    name: String,
}

impl Visitor {
    async fn answer(&mut self, a: &Answer) -> bool {
        let sent = write_message(&mut self.send, a).await.is_some();
        if !matches!(a, Answer::Welcome { .. }) {
            // Give the refusal time to arrive before the connection drops.
            let _ = timeout(Duration::from_secs(2), self.conn.closed()).await;
        }
        sent
    }
}

async fn greet(incoming: iroh::endpoint::Incoming, password: [u8; 32]) -> Option<Visitor> {
    let conn = incoming.await.ok()?;
    let (send, mut recv) = conn.accept_bi().await.ok()?;
    let hello: Hello = read_message(&mut recv).await?;
    let mut visitor = Visitor { conn, send, name: clean_name(&hello.name) };
    let wrong = hello.password.iter().zip(password).fold(0, |d, (a, b)| d | (a ^ b));
    if wrong != 0 {
        visitor.answer(&Answer::WrongCode).await;
        return None;
    }
    Some(visitor)
}

/// Names come from the other computer, so keep them short and printable.
fn clean_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(16).collect();
    if n.trim().is_empty() { "FRIEND".into() } else { n.trim().to_string() }
}

async fn write_message<T: Serialize>(send: &mut SendStream, msg: &T) -> Option<()> {
    let body = serde_json::to_vec(msg).ok()?;
    send.write_all(&(body.len() as u16).to_be_bytes()).await.ok()?;
    send.write_all(&body).await.ok()
}

async fn read_message<T: for<'a> Deserialize<'a>>(recv: &mut RecvStream) -> Option<T> {
    let mut len = [0; 2];
    recv.read_exact(&mut len).await.ok()?;
    let len = u16::from_be_bytes(len) as usize;
    if len > 2048 {
        return None;
    }
    let mut body = vec![0; len];
    recv.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

/// Something that can carry small packets, possibly losing some.
pub trait Datagrams: Sync {
    fn send(&self, packet: Vec<u8>) -> bool;
    fn recv(&self) -> impl Future<Output = Option<Vec<u8>>> + Send;
}

impl Datagrams for Connection {
    fn send(&self, packet: Vec<u8>) -> bool {
        use iroh::endpoint::SendDatagramError::*;
        // A packet that does not fit right now is simply sent again later.
        !matches!(
            self.send_datagram(packet.into()),
            Err(ConnectionLost(_) | UnsupportedByPeer | Disabled)
        )
    }
    async fn recv(&self) -> Option<Vec<u8>> {
        self.read_datagram().await.ok().map(|b| b.to_vec())
    }
}

/// Move frames between a cable and a datagram connection until either side ends.
pub async fn carry(net: &impl Datagrams, mut device: DeviceEnd) {
    let mut arq = Arq::default();
    let mut resend = interval(RESEND);
    resend.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_sent = Instant::now();
    let mut last_heard = Instant::now();
    let reason = loop {
        tokio::select! {
            biased;
            packet = net.recv() => {
                let Some(packet) = packet else { break "the connection was lost" };
                last_heard = Instant::now();
                let (fresh, confirm) = arq.on_packet(&packet);
                if confirm {
                    net.send(arq.packet());
                    last_sent = Instant::now();
                }
                for f in fresh {
                    if device.events.send(PortEvent::Frame(f)).is_err() {
                        return;
                    }
                }
            }
            frame = device.frames.recv() => {
                let Some(frame) = frame else { return };
                if !arq.push(frame) || !net.send(arq.packet()) {
                    break "the connection was lost";
                }
                last_sent = Instant::now();
                resend.reset();
            }
            _ = resend.tick() => {
                if last_heard.elapsed() > DEAD_AFTER {
                    break "your friend's computer stopped answering";
                }
                if arq.waiting() || last_sent.elapsed() >= PING_EVERY {
                    if !net.send(arq.packet()) {
                        break "the connection was lost";
                    }
                    last_sent = Instant::now();
                }
            }
        }
    };
    let _ = device.events.send(PortEvent::Closed(reason.into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_codes() {
        let c = RoomCode::random();
        assert_eq!(RoomCode::parse(&c.to_string()).unwrap(), c);
        let a = RoomCode::parse(" k7qm-2xpr ").unwrap();
        assert_eq!(a.to_string(), "K7QM-2XPR");
        assert!(RoomCode::parse("K7QM-2XP").is_err());
        assert!(RoomCode::parse("K7QM-2XP0").is_err());
        let b = RoomCode::parse("K7QM-2XPS").unwrap();
        assert_eq!(a.keys().0.to_bytes(), a.keys().0.to_bytes());
        assert_ne!(a.keys().0.to_bytes(), b.keys().0.to_bytes());
        assert_ne!(a.keys().0.to_bytes(), a.keys().1);
    }

    #[test]
    fn friend_names_are_cleaned() {
        assert_eq!(clean_name("  ROCKY\n\u{7} "), "ROCKY");
        assert_eq!(clean_name("\n"), "FRIEND");
        assert_eq!(clean_name(&"A".repeat(500)).len(), 16);
    }
}
