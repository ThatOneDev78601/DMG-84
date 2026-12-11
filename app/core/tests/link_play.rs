//! Whole trades and battles between two simulated calculators.
#![cfg(feature = "sim")]

use std::sync::Mutex;
use std::time::Duration;

use tiboy_link_core::cable::{Cable, LinkPort, Side};
use tiboy_link_core::online::{carry, Datagrams};
use tiboy_link_core::sim::{Crystal, Failure};
use tokio::sync::mpsc;
use tokio::time::{sleep, Instant};

const CRYSTAL_GRACE: u32 = 10;

struct Rng(u32);
impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % n
    }
}

/// An internet connection with delay, jitter, loss and (as a result) reordering.
struct Internet {
    out: mpsc::UnboundedSender<Vec<u8>>,
    inbox: tokio::sync::Mutex<mpsc::UnboundedReceiver<Vec<u8>>>,
    rng: Mutex<Rng>,
    one_way_ms: u32,
    jitter_ms: u32,
    loss_per_mille: u32,
    /// Chance per thousand that a packet is held up (a relay server's queue), and for how long.
    stall_per_mille: u32,
    stall_ms: u32,
    /// Packets leave in order, like a relay server's TCP connection.
    in_order: bool,
    last_due: Mutex<Instant>,
}

impl Internet {
    fn pair(one_way_ms: u32, jitter_ms: u32, loss_per_mille: u32, seed: u32) -> (Internet, Internet) {
        let (atx, arx) = mpsc::unbounded_channel();
        let (btx, brx) = mpsc::unbounded_channel();
        let make = |out, inbox, seed| Internet {
            out,
            inbox: tokio::sync::Mutex::new(inbox),
            rng: Mutex::new(Rng(seed)),
            one_way_ms,
            jitter_ms,
            loss_per_mille,
            stall_per_mille: 0,
            stall_ms: 0,
            in_order: false,
            last_due: Mutex::new(Instant::now()),
        };
        (make(btx, arx, seed | 1), make(atx, brx, seed.rotate_left(9) | 1))
    }
}

impl Datagrams for Internet {
    fn send(&self, packet: Vec<u8>) -> bool {
        let mut rng = self.rng.lock().unwrap();
        if rng.below(1000) >= self.loss_per_mille {
            let mut ms = self.one_way_ms + rng.below(self.jitter_ms + 1);
            if rng.below(1000) < self.stall_per_mille {
                ms += self.stall_ms / 2 + rng.below(self.stall_ms / 2 + 1);
            }
            let mut due = Instant::now() + Duration::from_millis(ms as u64);
            if self.in_order {
                let mut last = self.last_due.lock().unwrap();
                due = due.max(*last);
                *last = due;
            }
            let out = self.out.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(due).await;
                let _ = out.send(packet);
            });
        }
        true
    }
    async fn recv(&self) -> Option<Vec<u8>> {
        self.inbox.lock().await.recv().await
    }
}

/// Run both games side by side. A game that finishes first keeps playing (servicing its link)
/// until the other one is done too, as a real calculator would.
macro_rules! both {
    ($a:ident => $fa:expr, $b:ident => $fb:expr) => {{
        let (done_a, done_b) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        tokio::join!(
            async {
                let r = $fa;
                done_a.set(true);
                while !done_b.get() {
                    $a.idle(Duration::from_millis(20)).await;
                }
                r
            },
            async {
                let r = $fb;
                done_b.set(true);
                while !done_a.get() {
                    $b.idle(Duration::from_millis(20)).await;
                }
                r
            },
        )
    }};
}

struct Table {
    a: Crystal,
    b: Crystal,
    cables: Vec<Cable>,
}

/// Both calculators plugged into one computer.
fn one_computer() -> Table {
    let cable = Cable::new(None);
    let (pa, da) = LinkPort::pair();
    let (pb, db) = LinkPort::pair();
    cable.attach(Side::A, pa);
    cable.attach(Side::B, pb);
    Table { a: Crystal::new(da, Side::A), b: Crystal::new(db, Side::B), cables: vec![cable] }
}

/// One calculator on each of two computers.
fn two_computers(net: (Internet, Internet)) -> Table {
    two_computers_with(net, true)
}

fn two_computers_with(net: (Internet, Internet), rescue: bool) -> Table {
    let cable = || if rescue { Cable::new(None) } else { Cable::without_rescue() };
    let (host, guest) = (cable(), cable());
    let (pa, da) = LinkPort::pair();
    let (pb, db) = LinkPort::pair();
    host.attach(Side::A, pa);
    guest.attach(Side::B, pb);
    for (cable, side, net) in [(&host, Side::B, net.0), (&guest, Side::A, net.1)] {
        let (port, device) = LinkPort::pair();
        cable.attach(side, port);
        tokio::spawn(async move { carry(&net, device).await });
    }
    Table { a: Crystal::new(da, Side::A), b: Crystal::new(db, Side::B), cables: vec![host, guest] }
}

/// Party-sized data without the values Crystal's patch lists remove.
fn party(seed: u32) -> Vec<u8> {
    let mut r = Rng(seed);
    (0..444).map(|_| r.below(0xFD) as u8).collect()
}

/// Connect, swap random numbers, party and patch list, and check every byte.
async fn enter_room(t: &mut Table, a_waits_ms: u64, b_waits_ms: u64) -> Result<(), Failure> {
    let patience = Duration::from_secs(30);
    let (a, b) = (&mut t.a, &mut t.b);
    let (ra, rb) = both!(
        a => async {
            a.idle(Duration::from_millis(a_waits_ms)).await;
            a.find_partner(patience).await
        }.await,
        b => async {
            b.idle(Duration::from_millis(b_waits_ms)).await;
            b.find_partner(patience).await
        }.await
    );
    ra.and(rb)?;
    for block in 0..3 {
        let n = [10, 444, 200][block as usize];
        let (ma, mb) = (party(11 + block), party(99 + block));
        let (ga, gb) = both!(a => a.exchange_block(&ma[..n]).await, b => b.exchange_block(&mb[..n]).await);
        assert_eq!(ga?[..n], mb[..n], "A received B's block {block} wrong");
        assert_eq!(gb?[..n], ma[..n], "B received A's block {block} wrong");
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Battle {
    Fine,
    OutOfSync,
    Failed(Failure),
}

async fn battle(t: &mut Table, turns: u32, grace: u32, rng: &mut Rng) -> Battle {
    let (a, b) = (&mut t.a, &mut t.b);
    for turn in 0..turns {
        let (ca, cb) = ((turn * 3 % 13) as u8, (turn * 5 % 13 + 1) as u8);
        let (wa, wb) = (rng.below(4000) as u64, rng.below(4000) as u64);
        // Text and animations between choices, the same on both sides.
        let show = 2500 + rng.below(2000) as u64;
        let (ra, rb) = both!(
            a => async {
                a.idle(Duration::from_millis(wa)).await;
                let r = a.exchange_choice(ca, grace).await;
                a.idle(Duration::from_millis(show)).await;
                r
            }.await,
            b => async {
                b.idle(Duration::from_millis(wb)).await;
                let r = b.exchange_choice(cb, grace).await;
                b.idle(Duration::from_millis(show)).await;
                r
            }.await
        );
        match (ra, rb) {
            (Ok(x), Ok(y)) if x == cb && y == ca => {}
            (Ok(_), Ok(_)) => return Battle::OutOfSync,
            (Err(e), _) | (_, Err(e)) => return Battle::Failed(e),
        }
    }
    Battle::Fine
}

#[tokio::test(start_paused = true)]
async fn trade_then_battle_on_one_computer_whoever_goes_first() {
    for (a, b) in [(0, 0), (5000, 0), (0, 5000), (700, 90)] {
        let mut t = one_computer();
        enter_room(&mut t, a, b).await.unwrap();
        // Leave the Trade Center and go straight into a battle, without reconnecting USB.
        t.a.leave_room();
        t.b.leave_room();
        enter_room(&mut t, b, a).await.unwrap();
        assert_eq!(battle(&mut t, 20, CRYSTAL_GRACE, &mut Rng(5)).await, Battle::Fine);
        let s = t.cables[0].status.borrow().clone();
        assert_eq!(s.retries, 0);
        assert!(s.exchanged > 1300, "{s:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_player_can_enter_the_room_before_the_other_calculator_is_plugged_in() {
    let cable = Cable::new(None);
    let (pb, db) = LinkPort::pair();
    cable.attach(Side::B, pb);
    let mut b = Crystal::new(db, Side::B);
    let early = tokio::spawn(async move {
        let r = b.find_partner(Duration::from_secs(60)).await;
        (r, b)
    });
    sleep(Duration::from_secs(8)).await;
    let (pa, da) = LinkPort::pair();
    cable.attach(Side::A, pa);
    let mut a = Crystal::new(da, Side::A);
    a.find_partner(Duration::from_secs(10)).await.unwrap();
    let (r, _b) = early.await.unwrap();
    r.unwrap();
}

#[tokio::test(start_paused = true)]
async fn online_trade_and_battle_with_typical_home_internet() {
    for seed in 1..=6 {
        // 60 ms round trip, some jitter, 1% loss
        let mut t = two_computers(Internet::pair(28, 8, 10, seed * 7919));
        enter_room(&mut t, 0, 3000).await.unwrap();
        assert_eq!(battle(&mut t, 20, CRYSTAL_GRACE, &mut Rng(seed)).await, Battle::Fine);
    }
}

async fn trades(one_way: u32, runs: u32, rescue: bool) -> (u32, u64) {
    let (mut ok, mut rescued) = (0, 0);
    for seed in 1..=runs {
        let mut t = two_computers_with(Internet::pair(one_way, one_way / 5, 0, seed * 7717), rescue);
        ok += u32::from(enter_room(&mut t, 0, 0).await.is_ok());
        rescued += t.cables.iter().map(|c| c.status.borrow().rescued).sum::<u64>();
    }
    (ok, rescued)
}

/// The calculator gives up on a byte after 300 ms. When the round trip is close to that, the
/// cable answering late requests from the open announcement keeps trades alive.
#[tokio::test(start_paused = true)]
async fn the_cable_keeps_slow_trades_alive() {
    let (with, rescued) = trades(145, 3, true).await;
    let (without, _) = trades(145, 3, false).await;
    println!("~319 ms round trip: {with}/3 trades with the cable's help ({rescued} late answers), {without}/3 without");
    assert_eq!(with, 3);
    assert_eq!(without, 0);
    assert!(rescued > 0);
}

/// `cargo test -p tiboy-link-core --features sim --release --test link_play rescue_survey -- --ignored --nocapture`
#[tokio::test(start_paused = true)]
#[ignore]
async fn rescue_survey() {
    for one_way in [115, 130, 145, 160] {
        let (with, rescued) = trades(one_way, 10, true).await;
        let (without, _) = trades(one_way, 10, false).await;
        println!("~{} ms: trades {with}/10 with the cable's help ({rescued} late answers), {without}/10 without", one_way * 2 + one_way / 5);
    }
}

/// Prints how often sessions survive at different round trips. Run with:
/// `cargo test -p tiboy-link-core --features sim --release --test link_play -- --ignored --nocapture`
#[test]
#[ignore]
fn survey_of_round_trip_times() {
    const RUNS: u32 = 10;
    println!("round trip | loss | trades ok | 20-turn battles ok | time to enter");
    let jobs: Vec<_> = [0, 20]
        .into_iter()
        .flat_map(|loss| [40, 55, 70, 85, 100, 120, 140].map(|one_way| (loss, one_way)))
        .map(|(loss, one_way)| {
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .start_paused(true)
                    .build()
                    .unwrap();
                let (mut trades, mut battles, mut setup) = (0, 0, Duration::ZERO);
                for seed in 1..=RUNS {
                    rt.block_on(async {
                        let net = Internet::pair(one_way, one_way / 5, loss, seed * 104_729);
                        let mut t = two_computers(net);
                        let began = Instant::now();
                        if enter_room(&mut t, 0, 0).await.is_err() {
                            return;
                        }
                        trades += 1;
                        setup += began.elapsed();
                        let result = battle(&mut t, 20, CRYSTAL_GRACE, &mut Rng(seed)).await;
                        battles += u32::from(result == Battle::Fine);
                    });
                }
                format!(
                    "~{:3} ms | {:.0}% | {trades}/{RUNS} | {battles}/{RUNS} | {:.0}s",
                    one_way * 2 + one_way / 5,
                    loss as f64 / 10.0,
                    setup.as_secs_f64() / f64::from(trades.max(1)),
                )
            })
        })
        .collect();
    for j in jobs {
        println!("{}", j.join().unwrap());
    }
}
