//! Simulated calculators for tests and the demo mode.
//!
//! [`LinkCalc`] follows the rules of `src/link_ram.asm` (link-rev16): one-shot arms matched
//! by number, 3 tries of 100 ms per byte, the repeated-answer cache and the fixed listener
//! during the opening handshake. [`Crystal`] runs Pokémon Crystal's own serial routines
//! (pokecrystal `home/serial.asm`) on top of it. Times are the real ones, so tests show what
//! a slow connection does to a trade or battle. It is a model: it cannot prove that
//! physical calculators behave the same way.

use std::time::Duration;

use tokio::time::{sleep, timeout_at, Instant};

use crate::cable::{DeviceEnd, PortEvent, Side};
use crate::frame::{Frame, Kind, SC_STILL_ARMED};

const FRAME: Duration = Duration::from_micros(16_742);
const REPLY_WAIT: Duration = Duration::from_millis(100);
const REPLY_TRIES: u32 = 3;
const ARM_WAIT: Duration = Duration::from_millis(500);

const NOT_ESTABLISHED: u8 = 0xFF;
const EXTERNAL_CLOCK: u8 = 0x01;
const INTERNAL_CLOCK: u8 = 0x02;
const PREAMBLE: u8 = 0xFD;
const NO_DATA: u8 = 0xFE;
const BATTLE: u8 = 0x80;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// TIBOYLNK's "link timeout" runtime error: the session ends without saving.
    LinkTimeout,
    /// One game waited forever for the other.
    Stuck,
}

struct LinkCalc {
    end: DeviceEnd,
    listener: bool,
    tx_seq: u8,
    peer_arm: Option<u8>,
    arm: Option<(u8, u8)>, // (number, byte to answer with)
    cache: Option<(Frame, u8)>,
    answer: Option<(u8, u8)>,
    frames_run: u32,
    // Crystal's HRAM
    status: u8,
    sb: u8,
    send: u8,
    receive: u8,
    new_data: bool,
}

impl LinkCalc {
    fn put(&self, f: Frame) {
        let _ = self.end.events.send(PortEvent::Frame(f));
    }
    fn next_seq(&mut self) -> u8 {
        self.tx_seq = self.tx_seq.wrapping_add(1);
        self.tx_seq
    }

    /// `_lwsc_slave`: writing $80 to SC.
    fn arm(&mut self) {
        if self.listener && self.status == NOT_ESTABLISHED && self.arm.is_some() {
            return; // the listener keeps its first arm through the opening handshake
        }
        let seq = self.next_seq();
        self.arm = Some((seq, self.sb));
        self.put(Frame::new(Kind::SlaveReady, seq, self.sb, 0xFE, 0));
    }

    fn cancel(&mut self) {
        if self.arm.take().is_some() {
            self.put(Frame::new(Kind::SlaveCancel, 0, 0xFF, 0x7E, 0));
        }
    }

    /// `Serial` in pokecrystal: the interrupt after a byte has been swapped.
    fn serial_interrupt(&mut self, got: u8) {
        if self.status == NOT_ESTABLISHED {
            if got == EXTERNAL_CLOCK || got == INTERNAL_CLOCK {
                self.receive = got;
                self.status = got;
                self.sb = 0;
                if got == EXTERNAL_CLOCK {
                    self.arm();
                }
            }
        } else {
            self.receive = got;
            self.sb = self.send;
            if self.status == EXTERNAL_CLOCK {
                self.arm();
            }
        }
        self.new_data = true;
        self.send = NO_DATA;
    }

    /// `link_handle_rx_pkt`
    fn on_frame(&mut self, f: Frame) {
        match f.kind() {
            Kind::Hello | Kind::Ping => {}
            Kind::Bye | Kind::SlaveCancel => self.peer_arm = None,
            Kind::SlaveReady => self.peer_arm = Some(f.seq()),
            Kind::MasterRequest => {
                if let Some((old, byte)) = self.cache {
                    if old == f {
                        return self.put(Frame::new(Kind::SlaveResponse, f.seq(), byte, 0x7E, 0));
                    }
                }
                let Some((number, byte)) = self.arm else { return };
                if number != f.arg() {
                    return;
                }
                self.cache = Some((f, byte));
                self.arm = None;
                self.put(Frame::new(Kind::SlaveResponse, f.seq(), byte, 0x7E, 0));
                self.serial_interrupt(f.sb());
            }
            Kind::SlaveResponse => {
                self.answer = Some((f.seq(), f.sb()));
                if f.sc() == SC_STILL_ARMED {
                    self.peer_arm = Some(f.arg());
                }
            }
        }
    }

    /// Handle traffic until `deadline` or until `done` says so.
    async fn pump(&mut self, deadline: Instant, done: impl Fn(&Self) -> bool) -> bool {
        loop {
            if done(self) {
                return true;
            }
            match timeout_at(deadline, self.end.frames.recv()).await {
                Ok(Some(f)) => self.on_frame(f),
                Ok(None) => {
                    sleep(deadline - Instant::now()).await;
                    return done(self);
                }
                Err(_) => return done(self),
            }
        }
    }

    /// One emulated video frame, with TIBOYLNK's keepalive every 32.
    async fn frame(&mut self) {
        self.pump(Instant::now() + FRAME, |_| false).await;
        self.frames_run += 1;
        if self.frames_run.is_multiple_of(32) {
            self.put(Frame::new(Kind::Hello, 0, 0, 0, 12));
        }
    }

    /// `_lwsc_master`: writing $81 to SC. The game is frozen until the byte is swapped.
    async fn clock(&mut self) -> Result<(), Failure> {
        self.cancel();
        let linked = self.status == INTERNAL_CLOCK;
        if self.peer_arm.is_none() {
            // Collect anything already here, as link_pump_usb does.
            self.pump(Instant::now(), |c| c.peer_arm.is_some()).await;
        }
        if self.peer_arm.is_none() && linked {
            self.pump(Instant::now() + ARM_WAIT, |c| c.peer_arm.is_some()).await;
        }
        let Some(target) = self.peer_arm.take() else {
            if linked {
                return Err(Failure::LinkTimeout);
            }
            self.serial_interrupt(0xFF);
            return Ok(());
        };
        let seq = self.next_seq();
        self.answer = None;
        for _ in 0..REPLY_TRIES {
            self.put(Frame::new(Kind::MasterRequest, seq, self.sb, 0xFF, target));
            let got = |c: &Self| c.answer.is_some_and(|(s, _)| s == seq);
            if self.pump(Instant::now() + REPLY_WAIT, got).await {
                let byte = self.answer.take().unwrap().1;
                self.serial_interrupt(byte);
                return Ok(());
            }
        }
        if linked {
            return Err(Failure::LinkTimeout);
        }
        self.serial_interrupt(0xFF);
        Ok(())
    }
}

/// Pokémon Crystal at the Cable Club.
pub struct Crystal {
    calc: LinkCalc,
}

impl Crystal {
    pub fn new(end: DeviceEnd, side: Side) -> Crystal {
        let calc = LinkCalc {
            end,
            listener: side == Side::B,
            tx_seq: 0,
            peer_arm: None,
            arm: None,
            cache: None,
            answer: None,
            frames_run: 0,
            status: NOT_ESTABLISHED,
            sb: 0,
            send: 0,
            receive: 0,
            new_data: false,
        };
        calc.put(Frame::new(Kind::Hello, 0, 0, 0, 12));
        Crystal { calc }
    }

    /// Is the cable still connected to this calculator?
    pub fn plugged_in(&self) -> bool {
        !self.calc.end.events.is_closed()
    }

    /// Walk around without using the link, only sending keepalives.
    pub async fn idle(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.calc.frame().await;
        }
    }

    /// Leave the Cable Club and forget the connection, as the game does between sessions.
    pub fn leave_room(&mut self) {
        self.calc.cancel();
        self.calc.status = NOT_ESTABLISHED;
        self.calc.send = 0;
        self.calc.receive = 0;
    }

    /// "Please wait": both games look for each other, each trying both clock roles.
    pub async fn find_partner(&mut self, patience: Duration) -> Result<(), Failure> {
        let end = Instant::now() + patience;
        while Instant::now() < end {
            let c = &mut self.calc;
            c.sb = INTERNAL_CLOCK;
            c.arm();
            c.frame().await;
            if c.status != NOT_ESTABLISHED {
                return Ok(());
            }
            if !c.listener {
                c.sb = EXTERNAL_CLOCK;
                c.clock().await?;
                if c.status != NOT_ESTABLISHED {
                    return Ok(());
                }
            }
            c.frame().await;
            if c.status != NOT_ESTABLISHED {
                return Ok(());
            }
        }
        Err(Failure::Stuck)
    }

    /// `Serial_ExchangeByte`
    async fn exchange_byte(&mut self, mine: u8) -> Result<u8, Failure> {
        let c = &mut self.calc;
        loop {
            c.send = mine;
            c.new_data = false;
            if c.status == INTERNAL_CLOCK {
                c.clock().await?;
            } else if !c.pump(Instant::now() + Duration::from_secs(20), |c| c.new_data).await {
                return Err(Failure::Stuck);
            }
            if c.receive != NO_DATA {
                return Ok(c.receive);
            }
            c.frame().await;
        }
    }

    /// `Serial_ExchangeBytes`: swap a whole block (random numbers, party, patch list).
    ///
    /// The result holds the other side's block after its preamble, followed by padding.
    pub async fn exchange_block(&mut self, mine: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut out = vec![PREAMBLE; 7];
        out.extend_from_slice(mine);
        out.extend_from_slice(&[0; 8]);
        let mut theirs = Vec::new();
        let mut ignoring = true;
        while theirs.len() < out.len() {
            let got = self.exchange_byte(out[theirs.len()]).await?;
            if !ignoring {
                theirs.push(got);
            } else if got == PREAMBLE {
                ignoring = false;
            }
        }
        let start = theirs.iter().position(|&b| b != PREAMBLE).unwrap_or(theirs.len());
        Ok(theirs.split_off(start))
    }

    /// `WaitLinkTransfer`: swap menu choices and battle moves.
    ///
    /// `grace` is how many frames the game keeps offering its choice after it has seen the
    /// other one. Crystal uses 10. Nintendo's own wireless patch raised it to 26.
    pub async fn exchange_choice(&mut self, choice: u8, grace: u32) -> Result<u8, Failure> {
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut other = None;
        while other.is_none() {
            if Instant::now() > deadline {
                return Err(Failure::Stuck);
            }
            self.link_transfer(choice, &mut other).await?;
            self.calc.frame().await;
        }
        for _ in 0..grace {
            self.calc.frame().await;
            self.link_transfer(choice, &mut other).await?;
        }
        for _ in 0..grace {
            self.calc.frame().await;
            // `LinkDataReceived`
            self.calc.send = 0;
            if self.calc.status == INTERNAL_CLOCK {
                self.calc.clock().await?;
            }
        }
        Ok(other.unwrap())
    }

    /// `LinkTransfer`
    async fn link_transfer(&mut self, choice: u8, other: &mut Option<u8>) -> Result<(), Failure> {
        self.take_choice(other);
        self.calc.send = BATTLE | choice;
        if self.calc.status == INTERNAL_CLOCK {
            self.calc.clock().await?;
        }
        self.take_choice(other);
        Ok(())
    }

    fn take_choice(&mut self, other: &mut Option<u8>) {
        if self.calc.receive & 0xF0 == BATTLE {
            *other = Some(self.calc.receive & 0x0F);
            self.calc.receive = 0;
        }
    }
}

/// A simulated calculator at the TI-OS home screen, speaking the file-transfer protocol.
///
/// It checks requests strictly (packet sizes, acknowledgements, terminators), so a protocol
/// mistake fails a test here instead of confusing a real calculator.
pub struct FileCalc {
    pub device_id: [u8; 8],
    pub vars: std::sync::Arc<std::sync::Mutex<Vec<crate::tifile::Variable>>>,
    pub os: String,
    pub free_ram: u32,
    pub free_archive: u32,
    pub python: bool,
    /// Some OS versions end a file with an extra marker and some do not.
    pub sends_eot: bool,
    out: std::collections::VecDeque<Vec<u8>>,
    /// Messages waiting for the computer to acknowledge the previous packet.
    queued: std::collections::VecDeque<Vec<u8>>,
    partial: Vec<u8>,
    usb: Vec<u8>,
    incoming: Option<crate::tifile::Variable>,
    awaiting_ack: bool,
    limit: usize,
}

impl FileCalc {
    pub fn new(vars: Vec<crate::tifile::Variable>) -> FileCalc {
        FileCalc {
            device_id: 1u64.to_be_bytes(),
            vars: std::sync::Arc::new(std::sync::Mutex::new(vars)),
            os: "5.4.0.0034".into(),
            free_ram: 151_552,
            free_archive: 2_000_000,
            python: false,
            sends_eot: true,
            out: Default::default(),
            queued: Default::default(),
            partial: vec![],
            usb: vec![],
            incoming: None,
            awaiting_ack: false,
            limit: 250,
        }
    }

    fn raw(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut p = (body.len() as u32).to_be_bytes().to_vec();
        p.push(kind);
        p.extend_from_slice(body);
        p
    }

    fn reply(&mut self, kind: u16, body: &[u8]) {
        let mut v = (body.len() as u32).to_be_bytes().to_vec();
        v.extend_from_slice(&kind.to_be_bytes());
        v.extend_from_slice(body);
        let last = v.len().div_ceil(self.limit) - 1;
        for (i, part) in v.chunks(self.limit).enumerate() {
            self.queued.push_back(Self::raw(if i == last { 4 } else { 3 }, part));
        }
    }

    fn flush(&mut self) {
        if !self.awaiting_ack {
            if let Some(p) = self.queued.pop_front() {
                self.out.push_back(p);
                self.awaiting_ack = true;
            }
        }
    }

    fn header(v: &crate::tifile::Variable) -> Vec<u8> {
        let mut b = vec![0, v.name.len() as u8];
        b.extend_from_slice(&v.name);
        b.push(0);
        b.extend_from_slice(&5u16.to_be_bytes());
        let size = (v.data.len() as u32).to_be_bytes();
        let attrs: [(u16, &[u8]); 4] = [
            (1, &size),
            (2, &[0xF0, 0x07, 0x00, v.kind]),
            (3, &[v.archived as u8]),
            (8, &[0, 0, 0, v.version]),
        ];
        for (id, val) in attrs {
            b.extend_from_slice(&id.to_be_bytes());
            b.push(0);
            b.extend_from_slice(&(val.len() as u16).to_be_bytes());
            b.extend_from_slice(val);
        }
        b.extend_from_slice(&[0x00, 0x41, 1]); // an attribute this calculator does not have
        b
    }

    fn on_message(&mut self, kind: u16, b: &[u8]) {
        match kind {
            0x0001 => {
                assert_eq!(b, [0, 3, 0, 1, 0, 0, 0, 0, 0x07, 0xD0]);
                self.reply(0x0012, &[0, 0, 0x07, 0xD0]);
            }
            0x0007 => {
                let n = u16::from_be_bytes([b[0], b[1]]) as usize;
                assert_eq!(b.len(), 2 + n * 2);
                let mut out = (n as u16).to_be_bytes().to_vec();
                for id in b[2..].chunks(2) {
                    out.extend_from_slice(id);
                    let val: Option<Vec<u8>> = match id[1] {
                        0x05 => Some(self.device_id.to_vec()),
                        0x0E => Some([vec![0; 4], self.free_ram.to_be_bytes().to_vec()].concat()),
                        0x11 => Some([vec![0; 4], self.free_archive.to_be_bytes().to_vec()].concat()),
                        0x52 => Some([self.os.as_bytes(), b"\0"].concat()),
                        0x53 => Some(b"5.3.6.0017".to_vec()),
                        0x5D => self.python.then(|| vec![1]),
                        _ => None,
                    };
                    match val {
                        Some(v) => {
                            out.push(0);
                            out.extend_from_slice(&(v.len() as u16).to_be_bytes());
                            out.extend_from_slice(&v);
                        }
                        None => out.push(1),
                    }
                }
                self.reply(0x0008, &out);
            }
            0x0009 => {
                assert_eq!(b[..4], [0, 0, 0, 4]);
                assert_eq!(b[12..], [0, 1, 0, 1, 0, 1, 1]);
                let headers: Vec<_> = self.vars.lock().unwrap().iter().map(Self::header).collect();
                headers.iter().for_each(|h| self.reply(0x000A, h));
                self.reply(0xDD00, &[]);
            }
            0x000C => {
                let n = b[1] as usize;
                let name = &b[2..2 + n];
                let rest = &b[2 + n..];
                assert_eq!(
                    rest[..20],
                    [0, 1, 255, 255, 255, 255, 0, 3, 0, 3, 0, 8, 0, 1, 0, 1, 0, 0x11, 0, 4]
                );
                assert_eq!((&rest[24..], rest.len()), (&[0u8, 0][..], 26));
                let found = {
                    let vars = self.vars.lock().unwrap();
                    vars.iter()
                        .find(|v| v.name == name && rest[20..24] == [0xF0, 0x07, 0, v.kind])
                        .cloned()
                };
                match found {
                    Some(v) => {
                        self.reply(0x000A, &Self::header(&v));
                        self.reply(0x000D, &v.data);
                        if self.sends_eot {
                            self.reply(0xDD00, &[]);
                        }
                    }
                    None => self.reply(0xEE00, &[0, 0x0E]),
                }
            }
            0x000B => {
                let n = b[1] as usize;
                let rest = &b[2 + n + 1..];
                let size = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
                assert_eq!(rest[4..11], [1, 0, 3, 0, 2, 0, 4]);
                let (kind, archived, version) = (rest[14], rest[19] != 0, rest[27]);
                assert_eq!(rest.len(), 28);
                if archived && size as u32 > self.free_archive {
                    return self.reply(0xEE00, &[0, 0x0C]);
                }
                if !archived && size as u32 > self.free_ram {
                    return self.reply(0xEE00, &[0, 0x0C]);
                }
                self.incoming = Some(crate::tifile::Variable {
                    name: b[2..2 + n].to_vec(),
                    kind,
                    version,
                    archived,
                    data: vec![0; size],
                });
                self.reply(0xBB00, &[0, 1, 0x86, 0xA0]); // "give me a moment"
                self.reply(0xAA00, &[1]);
            }
            0x000D => {
                let mut v = self.incoming.take().expect("data without an announcement");
                assert_eq!(v.data.len(), b.len());
                v.data = b.to_vec();
                let mut vars = self.vars.lock().unwrap();
                vars.retain(|o| (&o.name, o.kind) != (&v.name, v.kind));
                vars.push(v);
                drop(vars);
                self.reply(0xAA00, &[1]);
            }
            0x0010 => {
                let n = b[1] as usize;
                let name = &b[2..2 + n];
                let attr = &b[2 + n..];
                assert_eq!(b[0], 0);
                assert_eq!(attr[..10], [0, 0, 1, 0, 0x11, 0, 4, 0xF0, 0x07, 0]);
                assert_eq!(attr[11..], [0, 0, 0, 0, 0]);
                let mut vars = self.vars.lock().unwrap();
                let before = vars.len();
                vars.retain(|v| v.name != name || v.kind != attr[10]);
                let deleted = vars.len() < before;
                drop(vars);
                if deleted {
                    self.reply(0xAA00, &[1]);
                } else {
                    self.reply(0xEE00, &[0, 0x0E]);
                }
            }
            0xDD00 => assert!(b.is_empty()),
            k => panic!("the computer sent an unknown message {k:#06X}"),
        }
    }

    fn on_packet(&mut self, p: &[u8]) {
        assert_eq!(u32::from_be_bytes(p[..4].try_into().unwrap()) as usize, p.len() - 5);
        match p[4] {
            1 => self.out.push_back(Self::raw(2, &250u32.to_be_bytes())),
            3 | 4 => {
                assert!(!self.awaiting_ack, "the computer talked over an unacknowledged packet");
                assert!(p.len() - 5 <= self.limit);
                self.partial.extend_from_slice(&p[5..]);
                self.out.push_back(Self::raw(5, &[0xE0, 0]));
                if p[4] == 4 {
                    let m = std::mem::take(&mut self.partial);
                    assert_eq!(u32::from_be_bytes(m[..4].try_into().unwrap()) as usize, m.len() - 6);
                    self.on_message(u16::from_be_bytes([m[4], m[5]]), &m[6..]);
                }
            }
            5 => {
                assert!(self.awaiting_ack, "unexpected acknowledgement");
                self.awaiting_ack = false;
            }
            k => panic!("unknown packet {k}"),
        }
        self.flush();
    }
}

impl crate::dusb::Pipe for FileCalc {
    async fn write(&mut self, data: &[u8]) -> crate::Result<()> {
        // USB only ends a transfer on a short packet, so a missing empty packet shows up here.
        self.usb.extend_from_slice(data);
        if !data.len().is_multiple_of(64) || data.is_empty() {
            let p = std::mem::take(&mut self.usb);
            self.on_packet(&p);
        }
        Ok(())
    }
    async fn read(&mut self, wait: Duration) -> crate::Result<Option<Vec<u8>>> {
        match self.out.pop_front() {
            Some(p) => Ok(Some(p)),
            None => {
                sleep(wait).await;
                Ok(None)
            }
        }
    }
}
