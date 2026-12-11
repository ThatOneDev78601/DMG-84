//! Uses the real iroh network, so these only run when asked:
//! `cargo test -p tiboy-link-core --features sim --test real_internet -- --ignored --nocapture`
#![cfg(feature = "sim")]

use std::time::{Duration, Instant};

use tiboy_link_core::cable::{Cable, LinkPort, Side};
use tiboy_link_core::online::{start, Phase, Role, RoomCode, Session};
use tiboy_link_core::sim::Crystal;

async fn until(s: &mut Session, what: &str, f: impl Fn(&Phase) -> bool) {
    let wait = s.status.wait_for(|s| f(&s.phase));
    tokio::time::timeout(Duration::from_secs(60), wait).await.expect(what).unwrap();
}

#[tokio::test]
#[ignore]
async fn two_computers_meet_by_room_code_and_trade() {
    let code = RoomCode::random();
    let t0 = Instant::now();
    let mut host = start(Role::Host, code.clone(), "GOLD".into());
    let mut guest = start(Role::Guest, code.clone(), "SILVER".into());
    until(&mut guest, "guest connects", |p| *p == Phase::Connected).await;
    until(&mut host, "host connects", |p| *p == Phase::Connected).await;
    println!("met in {:.1}s", t0.elapsed().as_secs_f64());
    assert_eq!(host.status.borrow().friend.as_deref(), Some("SILVER"));
    assert_eq!(guest.status.borrow().friend.as_deref(), Some("GOLD"));

    // A third person with the right code is turned away, not let into the game.
    let mut third = start(Role::Guest, code, "THIRD".into());
    until(&mut third, "third is refused", |p| matches!(p, Phase::Failed(_))).await;
    println!("third visitor: {:?}", third.status.borrow().phase);

    let (hc, gc) = (Cable::new(None), Cable::new(None));
    let (pa, da) = LinkPort::pair();
    let (pb, db) = LinkPort::pair();
    hc.attach(Side::A, pa);
    gc.attach(Side::B, pb);
    hc.attach(Side::B, host.ports.recv().await.unwrap());
    gc.attach(Side::A, guest.ports.recv().await.unwrap());
    let (mut a, mut b) = (Crystal::new(da, Side::A), Crystal::new(db, Side::B));
    let t1 = Instant::now();
    let wait = Duration::from_secs(20);
    let (x, y) = tokio::join!(a.find_partner(wait), b.find_partner(wait));
    x.unwrap();
    y.unwrap();
    let mine: Vec<u8> = (0..444).map(|i| (i * 7 % 250) as u8 | 1).collect();
    let theirs: Vec<u8> = (0..444).map(|i| (i * 3 % 250) as u8 | 1).collect();
    let before = hc.status.borrow().exchanged;
    let linger = Duration::from_secs(1);
    let (ga, gb) = tokio::join!(
        async {
            let r = a.exchange_block(&mine).await;
            println!("A done: {:?} {:?}", r.as_ref().err(), *hc.status.borrow());
            a.idle(linger).await; // a real calculator keeps serving its link
            r
        },
        async {
            let r = b.exchange_block(&theirs).await;
            println!("B done: {:?} after {} bytes", r.as_ref().err(), hc.status.borrow().exchanged - before);
            b.idle(linger).await;
            r
        }
    );
    assert_eq!(ga.unwrap()[..444], theirs[..]);
    assert_eq!(gb.unwrap()[..444], mine[..]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    println!("traded in {:.1}s, {:?}", t1.elapsed().as_secs_f64(), *hc.status.borrow());
    println!("host sees {:?}", *host.status.borrow());

    // The guest's computer drops out and comes back with the same code.
    let code = guest.code.clone();
    drop(guest);
    until(&mut host, "host notices", |p| *p == Phase::Reconnecting).await;
    let mut guest = start(Role::Guest, code, "SILVER".into());
    until(&mut guest, "guest returns", |p| *p == Phase::Connected).await;
    until(&mut host, "host sees the return", |p| *p == Phase::Connected).await;
    assert!(host.ports.recv().await.is_some());
    println!("reconnected, total {:.1}s", t0.elapsed().as_secs_f64());
}

/// Strict networks block direct connections, so everything goes through a relay server.
/// Trades must work there. Battles are reported, not required: relay servers sometimes hold
/// packets for 150-350 ms, longer than the 10 frames Crystal gives a battle move.
#[tokio::test]
#[ignore]
async fn works_when_only_the_relay_server_is_reachable() {
    use iroh::{endpoint::presets, Endpoint};
    use tiboy_link_core::online::start_with;
    let relay_only = || Endpoint::builder(presets::N0).clear_ip_transports();
    let code = RoomCode::random();
    let mut host = start_with(Role::Host, code.clone(), "GOLD".into(), relay_only);
    let mut guest = start_with(Role::Guest, code, "SILVER".into(), relay_only);
    until(&mut guest, "guest connects", |p| *p == Phase::Connected).await;
    let (hc, gc) = (Cable::new(None), Cable::new(None));
    let (pa, da) = LinkPort::pair();
    let (pb, db) = LinkPort::pair();
    hc.attach(Side::A, pa);
    gc.attach(Side::B, pb);
    let soon = Duration::from_secs(10);
    hc.attach(Side::B, tokio::time::timeout(soon, host.ports.recv()).await.unwrap().unwrap());
    gc.attach(Side::A, tokio::time::timeout(soon, guest.ports.recv()).await.unwrap().unwrap());
    let (mut a, mut b) = (Crystal::new(da, Side::A), Crystal::new(db, Side::B));
    let t0 = Instant::now();

    // Each game keeps running until both are done, as real calculators would.
    macro_rules! both {
        ($fa:expr, $fb:expr) => {{
            let (done_a, done_b) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
            tokio::join!(
                async { let r = $fa; done_a.set(true); while !done_b.get() { a.idle(Duration::from_millis(20)).await; } r },
                async { let r = $fb; done_b.set(true); while !done_a.get() { b.idle(Duration::from_millis(20)).await; } r },
            )
        }};
    }
    let wait = Duration::from_secs(20);
    let (x, y) = both!(a.find_partner(wait).await, b.find_partner(wait).await);
    x.unwrap();
    y.unwrap();
    for n in [10usize, 444, 200] {
        let (ma, mb): (Vec<u8>, Vec<u8>) =
            ((0..n).map(|i| (i * 7 % 250) as u8 | 1).collect(), (0..n).map(|i| (i * 3 % 250) as u8 | 1).collect());
        let (ga, gb) = both!(a.exchange_block(&ma).await, b.exchange_block(&mb).await);
        assert_eq!(ga.unwrap()[..n], mb[..]);
        assert_eq!(gb.unwrap()[..n], ma[..]);
    }
    let trade = t0.elapsed();
    let mut turns = 0;
    for turn in 0..12u8 {
        let (x, y) = both!(
            async { let r = a.exchange_choice(turn, 10).await; a.idle(Duration::from_secs(3)).await; r }.await,
            async { let r = b.exchange_choice(turn + 5, 10).await; b.idle(Duration::from_secs(3)).await; r }.await
        );
        if !matches!((x, y), (Ok(x), Ok(y)) if (x, y) == (turn + 5, turn)) {
            break;
        }
        turns += 1;
    }
    let s = hc.status.borrow().clone();
    println!(
        "relay only: trade data swapped in {:.0}s; battle went {turns}/12 turns; {} bytes, {} late answers rescued, worst {:.0} ms",
        trade.as_secs_f64(), s.exchanged, s.rescued, s.worst_ms
    );
}
