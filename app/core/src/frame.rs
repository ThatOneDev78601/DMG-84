//! The 16-byte `TBL1` wire frame spoken by TIBOYLNK (see `src/link_ram.asm`).

use std::fmt;

pub const FRAME_LEN: usize = 16;
pub const MAGIC: [u8; 4] = *b"TBL1";

/// `sc` value in a SLAVE_RSP that means "I replayed my answer and am still armed".
pub const SC_STILL_ARMED: u8 = 0xFE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Hello = 1,
    SlaveReady = 2,
    MasterRequest = 3,
    SlaveResponse = 4,
    Ping = 5,
    Bye = 6,
    SlaveCancel = 7,
}

impl Kind {
    pub fn from_byte(b: u8) -> Option<Kind> {
        Some(match b {
            1 => Kind::Hello,
            2 => Kind::SlaveReady,
            3 => Kind::MasterRequest,
            4 => Kind::SlaveResponse,
            5 => Kind::Ping,
            6 => Kind::Bye,
            7 => Kind::SlaveCancel,
            _ => return None,
        })
    }

    /// Keepalives carry no game data, so they may be dropped when a link is busy.
    pub fn is_keepalive(self) -> bool {
        matches!(self, Kind::Hello | Kind::Ping)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Frame(pub [u8; FRAME_LEN]);

impl Frame {
    pub fn new(kind: Kind, seq: u8, sb: u8, sc: u8, arg: u8) -> Frame {
        let mut b = [0u8; FRAME_LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4] = kind as u8;
        b[5] = seq;
        b[6] = sb;
        b[7] = sc;
        b[8] = arg;
        Frame(b)
    }

    pub fn bye() -> Frame {
        Frame::new(Kind::Bye, 0, 0, 0, 0)
    }

    /// Parse one frame. Unknown kinds are rejected so garbage never reaches a calculator.
    pub fn parse(bytes: &[u8]) -> Option<Frame> {
        let b: [u8; FRAME_LEN] = bytes.get(..FRAME_LEN)?.try_into().ok()?;
        if b[..4] != MAGIC {
            return None;
        }
        Kind::from_byte(b[4])?;
        Some(Frame(b))
    }

    /// Split a USB transfer into frames, ignoring anything that is not a frame.
    pub fn parse_all(bytes: &[u8]) -> impl Iterator<Item = Frame> + '_ {
        bytes.chunks(FRAME_LEN).filter_map(Frame::parse)
    }

    pub fn kind(&self) -> Kind {
        Kind::from_byte(self.0[4]).expect("validated in parse/new")
    }
    pub fn seq(&self) -> u8 {
        self.0[5]
    }
    pub fn sb(&self) -> u8 {
        self.0[6]
    }
    pub fn sc(&self) -> u8 {
        self.0[7]
    }
    /// Byte 8: protocol revision (HELLO), target arm (MASTER_REQ), next arm (SLAVE_RSP replay).
    pub fn arg(&self) -> u8 {
        self.0[8]
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}(seq={}, sb={:#04X}, sc={:#04X}, arg={})",
            self.kind(),
            self.seq(),
            self.sb(),
            self.sc(),
            self.arg()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_matches_the_assembly() {
        let f = Frame::new(Kind::MasterRequest, 49, 0x01, 0xFF, 7);
        assert_eq!(&f.0[..9], b"TBL1\x03\x31\x01\xFF\x07");
        assert_eq!(f.0[9..], [0; 7]);
        assert_eq!(Frame::parse(&f.0), Some(f));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(Frame::parse(b"TBL1"), None);
        assert_eq!(Frame::parse(&[0; 16]), None);
        let mut bad = Frame::bye().0;
        bad[4] = 99;
        assert_eq!(Frame::parse(&bad), None);
    }

    #[test]
    fn splits_concatenated_frames() {
        let a = Frame::new(Kind::Hello, 0, 0, 0, 12);
        let b = Frame::new(Kind::SlaveReady, 5, 2, 0xFE, 0);
        let joined = [a.0, b.0].concat();
        assert_eq!(Frame::parse_all(&joined).collect::<Vec<_>>(), vec![a, b]);
    }
}
