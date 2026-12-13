//! A ticker in one process: prices of a few shares fanned out to
//! watchers, each reading the shares it follows, one of them too slow to
//! keep up.
//!
//! ```text
//! cargo run -p sokkel-live --example ticker           # watch it for a few seconds
//! cargo run -p sokkel-live --example ticker -- check  # run it quickly and check what each saw
//! ```
//!
//! No sockets here: the hub alone, as a server would use it between the
//! code that publishes and the connections that read.

use std::time::Duration;

use sokkel_live::{Hub, RecvError};

/// A price in cents.
type Cents = u64;

/// What one watcher saw.
#[derive(Debug, Default)]
struct Seen {
    prices: usize,
    missed: u64,
    gaps: usize,
}

async fn watch(
    name: &'static str,
    hub: Hub<&'static str, Cents>,
    shares: Vec<&'static str>,
    pause: Duration,
    quiet: bool,
) -> Seen {
    let mut sub = hub.subscribe(shares);
    drop(hub);
    let mut seen = Seen::default();
    let mut last = std::collections::HashMap::new();
    loop {
        match sub.recv().await {
            Ok(d) => {
                seen.prices += 1;
                // A number that is not one more than the last on its topic
                // is a gap: what a client would notice on the wire.
                if let Some(prev) = last.insert(d.topic, d.seq)
                    && d.seq != prev + 1
                {
                    seen.gaps += 1;
                }
                if !quiet {
                    println!(
                        "{name:>6}: {} at {}.{:02}",
                        d.topic,
                        d.message / 100,
                        d.message % 100
                    );
                }
                tokio::time::sleep(pause).await;
            }
            Err(RecvError::Missed(n)) => {
                seen.missed += n;
                if !quiet {
                    println!("{name:>6}: fell behind, {n} prices dropped");
                }
            }
            Err(RecvError::Closed) => return seen,
        }
    }
}

#[tokio::main]
async fn main() {
    let check = std::env::args().nth(1).as_deref() == Some("check");
    let (ticks, every) = if check {
        (150, Duration::from_millis(1))
    } else {
        (60, Duration::from_millis(50))
    };

    // Each watcher holds at most 8 prices it has not read yet.
    let hub = Hub::<&'static str, Cents>::new(8);
    let ada = tokio::spawn(watch(
        "ada",
        hub.clone(),
        vec!["ACME", "INITECH"],
        Duration::ZERO,
        check,
    ));
    let bo = tokio::spawn(watch(
        "bo",
        hub.clone(),
        vec!["ACME"],
        Duration::ZERO,
        check,
    ));
    // Reads slower than prices come.
    let slow = tokio::spawn(watch(
        "slow",
        hub.clone(),
        vec!["ACME", "INITECH", "UMBRELLA"],
        Duration::from_millis(if check { 20 } else { 200 }),
        check,
    ));
    // Let the watchers subscribe before the first price.
    tokio::task::yield_now().await;
    while hub.subscriptions() < 3 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    let shares = ["ACME", "INITECH", "UMBRELLA"];
    for tick in 0..ticks {
        let share = shares[tick % shares.len()];
        let price = 10_000 + (tick as u64 * 37) % 500;
        hub.publish(&share, price);
        tokio::time::sleep(every).await;
    }
    // Closing ends each watcher once it has read what it holds.
    hub.close();
    let (ada, bo, slow) = (
        ada.await.unwrap_or_default(),
        bo.await.unwrap_or_default(),
        slow.await.unwrap_or_default(),
    );
    println!("ada saw {ada:?}\nbo saw {bo:?}\nslow saw {slow:?}");

    if check {
        let published = |n: usize| (0..ticks).filter(|t| t % shares.len() < n).count();
        let ok = slow.missed > 0
            && slow.prices as u64 + slow.missed == ticks as u64
            && slow.gaps > 0
            && ada.prices as u64 + ada.missed == published(2) as u64
            && bo.prices as u64 + bo.missed == published(1) as u64;
        if !ok {
            eprintln!("ticker: the counts do not add up");
            std::process::exit(1);
        }
        println!("ticker: ok");
    }
}
