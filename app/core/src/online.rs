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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
const LOBBY_LIMIT: usize = 32;
const LOBBY_TEXT_LIMIT: usize = 120;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LobbyKind {
    Chat,
    Ping,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LobbyMsg {
    pub kind: LobbyKind,
    pub sender: String,
    pub text: String,
    pub at: u64,
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub incoming: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LobbyState {
    Unavailable,
    Connecting,
    Ready,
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
    pub connection_id: u64,
    pub lobby: LobbyState,
    pub messages: Vec<LobbyMsg>,
    #[serde(skip)]
    lobby_send: Option<mpsc::Sender<LobbyMsg>>,
}

impl Default for OnlineStatus {
    fn default() -> Self {
        Self {
            phase: Phase::Starting, friend: None, rtt_ms: None, direct: None,
            connection_id: 0, lobby: LobbyState::Unavailable, messages: vec![], lobby_send: None,
        }
    }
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

impl Session {
    pub fn send_message(&self, kind: LobbyKind, text: &str) -> Result<()> {
        let text = lobby_text(text).ok_or_else(|| Error::Online("Enter a message first.".into()))?;
        let status = self.status.borrow();
        let send = status.lobby_send.as_ref()
            .ok_or_else(|| Error::Online("Lobby chat is unavailable for this connection.".into()))?;
        send.try_send(LobbyMsg { kind, sender: String::new(), text, at: 0, id: 0, incoming: false })
            .map_err(|err| Error::Online(match err {
                mpsc::error::TrySendError::Full(_) => "Too many messages. Try again in a moment.".into(),
                mpsc::error::TrySendError::Closed(_) => "Lobby chat is unavailable for this connection.".into(),
            }))
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    password: [u8; 32],
    name: String,
    #[serde(default)]
    lobby: bool,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Welcome { name: String, #[serde(default)] lobby: bool },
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
    let (status_tx, status) = watch::channel(OnlineStatus::default());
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
                s.lobby = LobbyState::Unavailable;
                s.lobby_send = None;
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
                let lobby = visitor.lobby;
                if !visitor.answer(&Answer::Welcome { name: self.my_name.clone(), lobby }).await {
                    next = joined.recv().await;
                    continue;
                }
                let id = visitor.conn.remote_id();
                let conn = visitor.conn.clone();
                let session = self.play(visitor.conn, visitor.name, Role::Host, lobby);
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
                Ok(Ok((conn, name, lobby))) => {
                    self.play(conn, name, Role::Guest, lobby).await;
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
    ) -> std::result::Result<(Connection, String, bool), Option<String>> {
        let conn = endpoint.connect(host, ALPN).await.map_err(|e| {
            tracing::debug!("connect: {e:#}");
            None
        })?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|_| None)?;
        let hello = Hello { password: self.password, name: self.my_name.clone(), lobby: true };
        write_message(&mut send, &hello).await.ok_or(None)?;
        match read_message(&mut recv).await.ok_or(None)? {
            Answer::Welcome { name, lobby } => Ok((conn, clean_name(&name), lobby)),
            Answer::Full => Err(Some("someone else is already in that room".into())),
            Answer::WrongCode => Err(Some("the host did not accept that code".into())),
        }
    }

    /// Carry frames until the connection ends.
    async fn play(&self, conn: Connection, friend: String, role: Role, lobby: bool) {
        let (port, device) = LinkPort::pair();
        if self.ports.send(port).is_err() {
            return;
        }
        self.status.send_modify(|s| {
            if s.friend.as_ref() != Some(&friend) {
                s.messages.clear();
            }
            s.friend = Some(friend.clone());
            s.phase = Phase::Connected;
            s.connection_id += 1;
            s.lobby = if lobby { LobbyState::Connecting } else { LobbyState::Unavailable };
            s.lobby_send = None;
            s.rtt_ms = None;
            s.direct = None;
        });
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
        let lobby_stream = async {
            if lobby {
                if let Ok(Some((send, recv))) = timeout(SETUP_TIME, open_lobby(&conn, role)).await {
                    self.exchange_lobby(send, recv, &friend).await;
                }
                self.status.send_modify(|s| {
                    s.lobby = LobbyState::Unavailable;
                    s.lobby_send = None;
                });
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            _ = carry(&conn, device) => {}
            _ = watch_path => {}
            _ = lobby_stream => {}
        }
        conn.close(0u32.into(), b"done");
    }

    async fn exchange_lobby(&self, mut send: SendStream, mut recv: RecvStream, friend: &str) {
        let (tx, mut outgoing) = mpsc::channel::<LobbyMsg>(8);
        self.status.send_modify(|s| {
            s.lobby = LobbyState::Ready;
            s.lobby_send = Some(tx);
        });
        let write = async {
            while let Some(mut msg) = outgoing.recv().await {
                msg.sender = self.my_name.clone();
                msg.at = lobby_time();
                if write_message(&mut send, &msg).await.is_none() {
                    break;
                }
                self.push_lobby(msg);
                sleep(Duration::from_millis(100)).await;
            }
        };
        let read = async {
            while let Some(mut msg) = read_message::<LobbyMsg>(&mut recv).await {
                if let Some(text) = lobby_text(&msg.text) {
                    msg.text = text;
                    msg.sender = friend.to_owned();
                    msg.at = lobby_time();
                    msg.incoming = true;
                    self.push_lobby(msg);
                }
                sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            _ = write => {}
            _ = read => {}
        }
    }

    fn push_lobby(&self, mut msg: LobbyMsg) {
        self.status.send_modify(|s| {
            msg.id = s.messages.last().map_or(1, |last| last.id + 1);
            if s.messages.len() >= LOBBY_LIMIT {
                s.messages.remove(0);
            }
            s.messages.push(msg);
        });
    }
}

async fn open_lobby(conn: &Connection, role: Role) -> Option<(SendStream, RecvStream)> {
    const VERSION: u8 = 1;
    let (mut send, mut recv) = match role {
        Role::Host => conn.accept_bi().await.ok()?,
        Role::Guest => conn.open_bi().await.ok()?,
    };
    if role == Role::Guest {
        write_message(&mut send, &VERSION).await?;
    }
    if read_message::<u8>(&mut recv).await? != VERSION {
        return None;
    }
    if role == Role::Host {
        write_message(&mut send, &VERSION).await?;
    }
    Some((send, recv))
}

fn lobby_time() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn lobby_text(text: &str) -> Option<String> {
    let text: String = text.trim().chars().filter(|c| !c.is_control()).take(LOBBY_TEXT_LIMIT).collect();
    (!text.trim().is_empty()).then_some(text)
}

struct Visitor {
    conn: Connection,
    send: SendStream,
    name: String,
    lobby: bool,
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
    let mut visitor = Visitor { conn, send, name: clean_name(&hello.name), lobby: hello.lobby };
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

    #[test]
    fn old_handshakes_are_accepted_both_ways() {
        #[derive(Serialize)]
        struct OldHello { password: [u8; 32], name: String }
        #[derive(Debug, Deserialize)]
        enum OldAnswer { Welcome { name: String }, Full, WrongCode }

        let hello = OldHello { password: [9; 32], name: "GOLD".into() };
        assert!(!serde_json::from_slice::<Hello>(&serde_json::to_vec(&hello).unwrap()).unwrap().lobby);
        let new_welcome = Answer::Welcome { name: "SILVER".into(), lobby: true };
        assert!(matches!(serde_json::from_slice::<OldAnswer>(&serde_json::to_vec(&new_welcome).unwrap()).unwrap(),
            OldAnswer::Welcome { name } if name == "SILVER"));
        let answer: Answer = serde_json::from_str(r#"{"Welcome":{"name":"GOLD"}}"#).unwrap();
        assert!(matches!(answer, Answer::Welcome { lobby: false, .. }));
        assert_eq!(ALPN, b"tiboy-link/1");
    }

    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn loopback_lobby_and_legacy_link_trade_frames() {
        use crate::cable::{Cable, Side};
        use crate::sim::Crystal;

        let bind = || Endpoint::builder(presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .clear_ip_transports().bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap()
            .alpns(vec![ALPN.to_vec()]).bind();
        let (host_endpoint, guest_endpoint) = tokio::try_join!(bind(), bind()).unwrap();
        let password = [42; 32];
        let code = RoomCode::parse("K7QM-2XPR").unwrap();
        let new_room = |role, name: &str| {
            let (status, rx) = watch::channel(OnlineStatus::default());
            let (ports, port_rx) = mpsc::unbounded_channel();
            let (stop, _) = mpsc::channel(1);
            (
                Room { status, ports, password, my_name: name.into() },
                Session { role, code: code.clone(), status: rx, ports: port_rx, _stop: stop },
            )
        };
        let (host_room, mut host) = new_room(Role::Host, "GOLD");
        let host_addr = EndpointAddr::from(host_endpoint.id()).with_ip_addr(host_endpoint.bound_sockets()[0]);
        let host_task = tokio::spawn(async move { host_room.host(&host_endpoint).await });
        let wait = Duration::from_secs(15);
        timeout(wait, async {
            let (guest_room, mut guest) = new_room(Role::Guest, "SILVER");
            let (conn, name, lobby) = guest_room.knock(&guest_endpoint, host_addr.clone()).await.unwrap();
            assert!(lobby);
            let guest_task = tokio::spawn(async move { guest_room.play(conn, name, Role::Guest, lobby).await });
            host.status.wait_for(|s| matches!(s.lobby, LobbyState::Ready)).await.unwrap();
            guest.status.wait_for(|s| matches!(s.lobby, LobbyState::Ready)).await.unwrap();

            let trade = async |host_port, guest_port| {
                let (hc, gc) = (Cable::new(None), Cable::new(None));
                let (pa, da) = LinkPort::pair();
                let (pb, db) = LinkPort::pair();
                hc.attach(Side::A, pa);
                hc.attach(Side::B, host_port);
                gc.attach(Side::A, guest_port);
                gc.attach(Side::B, pb);
                let (mut a, mut b) = (Crystal::new(da, Side::A), Crystal::new(db, Side::B));
                let (x, y) = tokio::join!(a.find_partner(wait), b.find_partner(wait));
                x.unwrap();
                y.unwrap();
                let (a, b) = tokio::join!(
                    async { let r = a.exchange_block(&[11; 64]).await; a.idle(Duration::from_millis(500)).await; r },
                    async { let r = b.exchange_block(&[17; 64]).await; b.idle(Duration::from_millis(500)).await; r },
                );
                assert_eq!(&a.unwrap()[..64], &[17; 64]);
                assert_eq!(&b.unwrap()[..64], &[11; 64]);
            };
            let ports = (host.ports.recv().await.unwrap(), guest.ports.recv().await.unwrap());
            tokio::join!(trade(ports.0, ports.1), async {
                guest.send_message(LobbyKind::Ping, "Entering Trade Center").unwrap();
                host.status.wait_for(|s| s.messages.iter().any(|m| {
                    m.incoming && m.sender == "SILVER" && m.text == "Entering Trade Center"
                })).await.unwrap();
                host.send_message(LobbyKind::Chat, "I'm ready!").unwrap();
                guest.status.wait_for(|s| s.messages.iter().any(|m| m.incoming && m.text == "I'm ready!")).await.unwrap();
            });
            guest_task.abort();

            // The original v1 client sends only a name and password, then uses datagrams.
            let legacy = guest_endpoint.connect(host_addr, ALPN).await.unwrap();
            let (mut greeting, mut answer) = legacy.open_bi().await.unwrap();
            write_message(&mut greeting, &serde_json::json!({"name": "LEGACY", "password": password})).await.unwrap();
            let answer: Answer = read_message(&mut answer).await.unwrap();
            assert!(matches!(answer, Answer::Welcome { lobby: false, .. }));
            let status = host.status.wait_for(|s| s.connection_id == 2).await.unwrap();
            assert!(matches!(status.lobby, LobbyState::Unavailable));
            drop(status);
            assert!(host.send_message(LobbyKind::Ping, "Ready").is_err());
            let (port, device) = LinkPort::pair();
            let relay = tokio::spawn(async move { carry(&legacy, device).await });
            trade(host.ports.recv().await.unwrap(), port).await;
            relay.abort();
        }).await.expect("local online trade and lobby finished");
        host_task.abort();
    }
}
