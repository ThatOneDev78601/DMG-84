//! A virtual Game Boy link cable with two ends.
//!
//! Each end is a [`LinkPort`]: a calculator on USB, or a friend's computer over the
//! internet. The cable passes frames through unchanged. TIBOYLNK already retries and
//! de-duplicates every byte end to end, so the cable must never invent, reorder or
//! answer game data: one made-up byte shifts a whole Pokémon party (see revision 5 in
//! the project history).
//!
//! The cable adds one thing. A calculator announces "I'm ready for a byte" exactly once.
//! If the other end is not there yet, that announcement would be lost and both games would
//! wait forever, so the cable remembers it and delivers it when the other end arrives.

use std::time::Duration;

use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::frame::{Frame, Kind, SC_STILL_ARMED};

/// Enough for seconds of play. A port that falls this far behind is stuck.
const QUEUE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Starts Crystal's opening handshake.
    A,
    /// Listens during the opening handshake.
    B,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::A, Side::B];

    pub fn other(self) -> Side {
        match self {
            Side::A => Side::B,
            Side::B => Side::A,
        }
    }
    /// `wValue` of the vendor handshake: 1 = clock source, 2 = listener.
    pub fn hint(self) -> u16 {
        self as u16 + 1
    }
}

pub enum PortEvent {
    Frame(Frame),
    Closed(String),
}

/// The cable's view of whatever is plugged into one end.
pub struct LinkPort {
    frames: mpsc::Sender<Frame>,
    events: mpsc::UnboundedReceiver<PortEvent>,
}

/// The device's view of the same port.
pub struct DeviceEnd {
    pub frames: mpsc::Receiver<Frame>,
    pub events: mpsc::UnboundedSender<PortEvent>,
}

impl LinkPort {
    pub fn pair() -> (LinkPort, DeviceEnd) {
        let (ftx, frx) = mpsc::channel(QUEUE);
        let (etx, erx) = mpsc::unbounded_channel();
        (LinkPort { frames: ftx, events: erx }, DeviceEnd { frames: frx, events: etx })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndStatus {
    pub attached: bool,
    /// A calculator is really there and talking (over the internet, the port can be
    /// attached while the friend's calculator is not).
    pub alive: bool,
    /// Link protocol revision from HELLO. Both ends should match.
    pub revision: Option<u8>,
    pub last_close: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CableStatus {
    pub a: EndStatus,
    pub b: EndStatus,
    /// Bytes both games swapped successfully.
    pub exchanged: u64,
    /// Requests a calculator had to repeat because the answer was slow.
    pub retries: u64,
    pub last_ms: f64,
    pub average_ms: f64,
    pub worst_ms: f64,
}

impl CableStatus {
    pub fn end(&self, side: Side) -> &EndStatus {
        match side {
            Side::A => &self.a,
            Side::B => &self.b,
        }
    }
    fn end_mut(&mut self, side: Side) -> &mut EndStatus {
        match side {
            Side::A => &mut self.a,
            Side::B => &mut self.b,
        }
    }
    pub fn ready(&self) -> bool {
        self.a.alive && self.b.alive
    }
}

enum Command {
    Attach(Side, LinkPort),
    Detach(Side),
}

/// Handle to a running cable. Dropping it unplugs both ends.
pub struct Cable {
    commands: mpsc::UnboundedSender<Command>,
    pub status: watch::Receiver<CableStatus>,
}

impl Cable {
    /// `trace` receives one readable line per game frame, for the session log.
    pub fn new(trace: Option<mpsc::UnboundedSender<String>>) -> Cable {
        let (commands, rx) = mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(CableStatus::default());
        tokio::spawn(Worker::new(status_tx, trace).run(rx));
        Cable { commands, status }
    }
    pub fn attach(&self, side: Side, port: LinkPort) {
        let _ = self.commands.send(Command::Attach(side, port));
    }
    pub fn detach(&self, side: Side) {
        let _ = self.commands.send(Command::Detach(side));
    }
}

#[derive(Default)]
struct End {
    port: Option<LinkPort>,
    /// The unanswered "ready for a byte" announcement from this end.
    armed: Option<Frame>,
    last_response: Option<u8>,
    request: Option<(Frame, Instant)>,
    last_heard: Option<Instant>,
}

/// TIBOYLNK sends HELLO every 32 frames in game and every 128 polls in its menu.
const SILENT_AFTER: Duration = Duration::from_secs(6);

struct Worker {
    ends: [End; 2],
    status: CableStatus,
    total_ms: f64,
    publish: watch::Sender<CableStatus>,
    trace: Option<mpsc::UnboundedSender<String>>,
    started: Instant,
}

impl Worker {
    fn new(
        publish: watch::Sender<CableStatus>,
        trace: Option<mpsc::UnboundedSender<String>>,
    ) -> Worker {
        Worker {
            ends: Default::default(),
            status: CableStatus::default(),
            total_ms: 0.0,
            publish,
            trace,
            started: Instant::now(),
        }
    }

    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            let [a, b] = &mut self.ends;
            tokio::select! {
                cmd = commands.recv() => match cmd {
                    Some(Command::Attach(side, port)) => self.attach(side, port),
                    Some(Command::Detach(side)) => self.detach(side, "disconnected"),
                    None => {
                        for side in Side::BOTH {
                            self.send(side, Frame::bye());
                        }
                        return;
                    }
                },
                ev = next_event(a) => self.on_event(Side::A, ev),
                ev = next_event(b) => self.on_event(Side::B, ev),
                _ = tick.tick() => self.check_silence(),
            }
            let status = &self.status;
            self.publish.send_if_modified(|s| {
                let changed = s != status;
                if changed {
                    s.clone_from(status);
                }
                changed
            });
        }
    }

    fn log(&self, text: impl FnOnce() -> String) {
        if let Some(t) = &self.trace {
            let _ = t.send(format!("[{:9.3}s] {}", self.started.elapsed().as_secs_f64(), text()));
        }
    }

    fn attach(&mut self, side: Side, port: LinkPort) {
        self.ends[side as usize] = End { port: Some(port), ..End::default() };
        *self.status.end_mut(side) = EndStatus { attached: true, ..EndStatus::default() };
        self.log(|| format!("{side:?} attached"));
        if let Some(ready) = self.ends[side.other() as usize].armed {
            self.log(|| format!("{side:?} <- {ready:?} (held until now)"));
            self.send(side, ready);
        }
    }

    fn detach(&mut self, side: Side, reason: &str) {
        if self.ends[side as usize].port.is_none() {
            return;
        }
        self.ends[side as usize] = End::default();
        *self.status.end_mut(side) =
            EndStatus { last_close: Some(reason.to_string()), ..EndStatus::default() };
        self.log(|| format!("{side:?} detached: {reason}"));
        // Clears "peer ready" on the remaining calculator.
        self.send(side.other(), Frame::bye());
    }

    fn check_silence(&mut self) {
        for side in Side::BOTH {
            let silent = self.ends[side as usize]
                .last_heard
                .is_none_or(|t| t.elapsed() > SILENT_AFTER);
            if silent {
                self.status.end_mut(side).alive = false;
            }
        }
    }

    fn send(&mut self, side: Side, frame: Frame) {
        let Some(port) = &self.ends[side as usize].port else { return };
        if frame.kind().is_keepalive() && port.frames.capacity() < QUEUE {
            return;
        }
        if port.frames.try_send(frame).is_err() {
            self.detach(side, "stopped accepting data");
        }
    }

    fn on_event(&mut self, side: Side, event: PortEvent) {
        let frame = match event {
            PortEvent::Closed(reason) => return self.detach(side, &reason),
            PortEvent::Frame(f) => f,
        };
        let now = Instant::now();
        self.ends[side as usize].last_heard = Some(now);
        self.status.end_mut(side).alive = true;
        self.observe(side, &frame, now);
        if !frame.kind().is_keepalive() {
            self.log(|| format!("{side:?} -> {:?}: {frame:?}", side.other()));
        }
        self.send(side.other(), frame);
    }

    /// Keep track of who is waiting for what. Never changes what gets forwarded.
    fn observe(&mut self, side: Side, frame: &Frame, now: Instant) {
        let [a, b] = &mut self.ends;
        let (me, peer) = if side == Side::A { (a, b) } else { (b, a) };
        match frame.kind() {
            Kind::Hello => self.status.end_mut(side).revision = Some(frame.arg()),
            Kind::Ping => {}
            Kind::Bye => {
                me.armed = None;
                self.status.end_mut(side).alive = false;
            }
            Kind::SlaveReady => me.armed = Some(*frame),
            Kind::SlaveCancel => me.armed = None,
            Kind::MasterRequest => match &me.request {
                Some((old, _)) if old == frame => self.status.retries += 1,
                _ => me.request = Some((*frame, now)),
            },
            Kind::SlaveResponse => {
                if frame.sc() == SC_STILL_ARMED {
                    me.armed = Some(Frame::new(
                        Kind::SlaveReady,
                        frame.arg(),
                        frame.sb(),
                        SC_STILL_ARMED,
                        0,
                    ));
                } else if me.last_response != Some(frame.seq()) {
                    // A repeated answer says nothing about the arm that may have followed it.
                    me.armed = None;
                }
                me.last_response = Some(frame.seq());
                if let Some((_, sent)) = peer.request.take_if(|(r, _)| r.seq() == frame.seq()) {
                    let ms = (now - sent).as_secs_f64() * 1000.0;
                    let s = &mut self.status;
                    s.exchanged += 1;
                    self.total_ms += ms;
                    s.last_ms = ms;
                    s.average_ms = self.total_ms / s.exchanged as f64;
                    s.worst_ms = s.worst_ms.max(ms);
                }
            }
        }
    }
}

async fn next_event(end: &mut End) -> PortEvent {
    match &mut end.port {
        Some(p) => p.events.recv().await.unwrap_or(PortEvent::Closed("closed".into())),
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn recv(d: &mut DeviceEnd) -> Option<Frame> {
        tokio::time::timeout(Duration::from_millis(100), d.frames.recv()).await.ok().flatten()
    }
    fn put(d: &DeviceEnd, f: Frame) {
        d.events.send(PortEvent::Frame(f)).ok().unwrap();
    }
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[tokio::test]
    async fn holds_the_ready_announcement_until_the_other_end_arrives() {
        let cable = Cable::new(None);
        let (pa, da) = LinkPort::pair();
        cable.attach(Side::A, pa);
        let old = Frame::new(Kind::SlaveReady, 4, 2, 0xFE, 0);
        let ready = Frame::new(Kind::SlaveReady, 5, 2, 0xFE, 0);
        put(&da, old);
        put(&da, ready);
        settle().await;
        let (pb, mut db) = LinkPort::pair();
        cable.attach(Side::B, pb);
        assert_eq!(recv(&mut db).await, Some(ready));
        assert_eq!(recv(&mut db).await, None);
    }

    #[tokio::test]
    async fn does_not_revive_a_cancelled_or_consumed_announcement() {
        for end in [
            Frame::new(Kind::SlaveCancel, 0, 0xFF, 0x7E, 0),
            Frame::new(Kind::SlaveResponse, 9, 2, 0x7E, 0),
        ] {
            let cable = Cable::new(None);
            let (pa, da) = LinkPort::pair();
            cable.attach(Side::A, pa);
            put(&da, Frame::new(Kind::SlaveReady, 5, 2, 0xFE, 0));
            put(&da, end);
            settle().await;
            let (pb, mut db) = LinkPort::pair();
            cable.attach(Side::B, pb);
            assert_eq!(recv(&mut db).await, None);
        }
    }

    #[tokio::test]
    async fn a_repeated_answer_keeps_the_newer_announcement() {
        let cable = Cable::new(None);
        let (pa, da) = LinkPort::pair();
        cable.attach(Side::A, pa);
        let answer = Frame::new(Kind::SlaveResponse, 9, 2, 0x7E, 0);
        let ready = Frame::new(Kind::SlaveReady, 6, 3, 0xFE, 0);
        put(&da, answer);
        put(&da, ready);
        put(&da, answer);
        settle().await;
        let (pb, mut db) = LinkPort::pair();
        cable.attach(Side::B, pb);
        assert_eq!(recv(&mut db).await, Some(ready));
    }

    #[tokio::test]
    async fn forwards_in_order_counts_retries_and_reports_unplug() {
        let cable = Cable::new(None);
        let (pa, mut da) = LinkPort::pair();
        let (pb, mut db) = LinkPort::pair();
        cable.attach(Side::A, pa);
        cable.attach(Side::B, pb);
        let req = Frame::new(Kind::MasterRequest, 7, 1, 0xFF, 5);
        let rsp = Frame::new(Kind::SlaveResponse, 7, 2, 0x7E, 0);
        put(&da, Frame::new(Kind::Hello, 0, 0, 0, 12));
        assert_eq!(recv(&mut db).await.unwrap().kind(), Kind::Hello);
        put(&da, req);
        put(&da, req);
        assert_eq!(recv(&mut db).await, Some(req));
        assert_eq!(recv(&mut db).await, Some(req));
        put(&db, rsp);
        put(&db, rsp);
        assert_eq!(recv(&mut da).await, Some(rsp));
        assert_eq!(recv(&mut da).await, Some(rsp));
        let s = cable.status.borrow().clone();
        assert_eq!((s.exchanged, s.retries), (1, 1));
        assert!(s.ready());
        assert_eq!(s.a.revision, Some(12));

        db.events.send(PortEvent::Closed("the calculator was unplugged".into())).ok().unwrap();
        assert_eq!(recv(&mut da).await.unwrap().kind(), Kind::Bye);
        settle().await;
        let s = cable.status.borrow().clone();
        assert!(!s.b.attached && s.a.attached && !s.ready());
        assert_eq!(s.b.last_close.as_deref(), Some("the calculator was unplugged"));
    }
}
