//! Reliable, ordered frames over unreliable datagrams, tuned for speed.
//!
//! TIBOYLNK gives up on a byte after about 300 ms. Ordinary stream retransmission waits
//! for a timeout that grows after each loss, which can use up that whole budget. Frames are
//! tiny, so instead every packet repeats everything not yet confirmed and goes out again
//! every [`RESEND`] until it is. One lost packet then costs about 25 ms.

use std::collections::VecDeque;
use std::time::Duration;

use crate::frame::{Frame, FRAME_LEN};

pub const RESEND: Duration = Duration::from_millis(25);
const VERSION: u8 = 1;
const HEADER: usize = 10;
const MAX_PER_PACKET: usize = 16;
/// The games trade one byte at a time, so a longer backlog means the connection is dead.
pub const MAX_BACKLOG: usize = 64;

#[derive(Default)]
pub struct Arq {
    first_unconfirmed: u32,
    unconfirmed: VecDeque<Frame>,
    next_expected: u32,
}

impl Arq {
    /// Queue a frame. Returns false when the other side has stopped confirming.
    pub fn push(&mut self, frame: Frame) -> bool {
        self.unconfirmed.push_back(frame);
        self.unconfirmed.len() <= MAX_BACKLOG
    }

    pub fn waiting(&self) -> bool {
        !self.unconfirmed.is_empty()
    }

    /// A packet confirming what we have and carrying everything still unconfirmed.
    pub fn packet(&self) -> Vec<u8> {
        let n = self.unconfirmed.len().min(MAX_PER_PACKET);
        let mut p = Vec::with_capacity(HEADER + n * FRAME_LEN);
        p.push(VERSION);
        p.extend_from_slice(&self.next_expected.to_be_bytes());
        p.extend_from_slice(&self.first_unconfirmed.to_be_bytes());
        p.push(n as u8);
        self.unconfirmed.iter().take(n).for_each(|f| p.extend_from_slice(&f.0));
        p
    }

    /// Returns newly arrived frames in order, and whether a confirmation should be sent.
    pub fn on_packet(&mut self, p: &[u8]) -> (Vec<Frame>, bool) {
        if p.len() < HEADER || p[0] != VERSION || p.len() != HEADER + p[9] as usize * FRAME_LEN {
            return (vec![], false);
        }
        let word = |at: usize| u32::from_be_bytes(p[at..at + 4].try_into().unwrap());
        let confirmed = word(1).wrapping_sub(self.first_unconfirmed) as usize;
        if confirmed <= self.unconfirmed.len() {
            self.unconfirmed.drain(..confirmed);
            self.first_unconfirmed = word(1);
        }
        let mut fresh = Vec::new();
        for (i, chunk) in p[HEADER..].chunks(FRAME_LEN).enumerate() {
            if word(5).wrapping_add(i as u32) == self.next_expected {
                match Frame::parse(chunk) {
                    Some(f) => fresh.push(f),
                    None => break,
                }
                self.next_expected = self.next_expected.wrapping_add(1);
            }
        }
        (fresh, p[9] > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Kind;

    fn frame(n: u32) -> Frame {
        Frame::new(Kind::MasterRequest, n as u8, (n >> 8) as u8, 0xFF, 0)
    }

    #[test]
    fn everything_arrives_once_in_order_despite_loss_duplication_and_reordering() {
        let mut rng = 0x2545_F491u32;
        let mut rand = move |n: u32| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng % n
        };
        let (mut a, mut b) = (Arq::default(), Arq::default());
        // start near the wrap-around point on purpose
        a.first_unconfirmed = u32::MAX - 50;
        b.next_expected = u32::MAX - 50;
        let (mut to_a, mut to_b) = (Vec::<Vec<u8>>::new(), Vec::<Vec<u8>>::new());
        let mut got = Vec::new();
        let mut sent = 0;
        for _ in 0..20_000 {
            if sent < 500 && a.unconfirmed.len() < 20 {
                assert!(a.push(frame(sent)));
                sent += 1;
            }
            if a.waiting() {
                to_b.push(a.packet());
            }
            for (queue, me, is_b) in [(&mut to_b, &mut b, true), (&mut to_a, &mut a, false)] {
                while !queue.is_empty() && rand(3) > 0 {
                    let i = rand(queue.len() as u32) as usize;
                    let p = if rand(4) == 0 { queue[i].clone() } else { queue.swap_remove(i) };
                    if rand(10) < 3 {
                        continue; // 30% loss
                    }
                    let (fresh, _) = me.on_packet(&p);
                    if is_b {
                        got.extend(fresh);
                    }
                }
            }
            to_a.push(b.packet());
            to_a.truncate(40);
            to_b.truncate(40);
        }
        assert_eq!(got, (0..500).map(frame).collect::<Vec<_>>());
        assert!(!a.waiting());
    }

    #[test]
    fn junk_packets_are_ignored() {
        let mut a = Arq::default();
        a.push(frame(1));
        for junk in [&[][..], &[1, 2, 3], &[9; 10], &[1, 0, 0, 0, 0, 0, 0, 0, 0, 5]] {
            assert_eq!(a.on_packet(junk), (vec![], false));
        }
        let mut wild = Arq { next_expected: 4_000_000, ..Default::default() }.packet();
        assert_eq!(a.on_packet(&wild), (vec![], false));
        assert!(a.waiting(), "a bogus confirmation must not drop frames");
        wild.push(0);
        assert_eq!(a.on_packet(&wild), (vec![], false));
    }
}
