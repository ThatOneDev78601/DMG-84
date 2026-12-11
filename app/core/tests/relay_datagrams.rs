//! Diagnostic: how do QUIC datagrams behave on a relay-only iroh path over time?
use std::time::{Duration, Instant};

use iroh::{endpoint::presets, Endpoint};

#[tokio::test]
#[ignore]
async fn datagram_gaps_over_relay() {
    const ALPN: &[u8] = b"diag";
    let relay_only = std::env::var_os("DIRECT").is_none();
    let b = |b: iroh::endpoint::Builder| if relay_only { b.clear_ip_transports() } else { b };
    let host = b(Endpoint::builder(presets::N0)).alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
    let guest = b(Endpoint::builder(presets::N0)).bind().await.unwrap();
    host.online().await;
    let addr = host.addr();
    let t0 = Instant::now();
    let server = tokio::spawn(async move {
        let conn = host.accept().await.unwrap().await.unwrap();
        let mut last = Instant::now();
        let mut gaps = vec![];
        while let Ok(Ok(d)) = tokio::time::timeout(Duration::from_secs(10), conn.read_datagram()).await {
            let gap = last.elapsed();
            if gap > Duration::from_millis(150) {
                gaps.push(format!("{:5.1}s: nothing for {} ms", t0.elapsed().as_secs_f64(), gap.as_millis()));
            }
            last = Instant::now();
            let _ = conn.send_datagram(d);
        }
        gaps
    });
    let conn = guest.connect(addr, ALPN).await.unwrap();
    let reader = {
        let conn = conn.clone();
        tokio::spawn(async move {
            let mut last = Instant::now();
            let mut gaps = vec![];
            while let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(5), conn.read_datagram()).await {
                let gap = last.elapsed();
                if gap > Duration::from_millis(150) {
                    gaps.push(format!("{:5.1}s: no echo for {} ms", t0.elapsed().as_secs_f64(), gap.as_millis()));
                }
                last = Instant::now();
            }
            gaps
        })
    };
    let mut ticker = tokio::time::interval(Duration::from_millis(25));
    while t0.elapsed() < Duration::from_secs(90) {
        ticker.tick().await;
        let _ = conn.send_datagram(vec![0u8; 42].into());
    }
    println!("relay only: {relay_only}");
    println!("guest->host: {:?}", server.await.unwrap());
    println!("echoes: {:?}", reader.await.unwrap());
}
