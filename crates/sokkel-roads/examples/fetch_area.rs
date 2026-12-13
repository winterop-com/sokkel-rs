//! Fetch an area's streets from Overpass and save them as a graph file.
//!
//! This asks a public Overpass server, which volunteers run: run it by
//! hand, now and then, never in tests or in a loop, and give a `user_agent`
//! that says who you are.
//!
//! ```sh
//! cargo run -p sokkel-roads --features fetch --example fetch_area -- \
//!     "my-app/0.1 (me@example.org)" 48.8584 2.2945 1500 area.road
//! ```
//!
//! The arguments: the `user_agent`, the center's latitude and longitude, the
//! radius in meters, and the file to write. The program then reads the
//! file back and routes across the area.

use sokkel_roads::fetch::Overpass;
use sokkel_roads::{BoundingBox, Metric, RoadGraph, ll};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [user_agent, lat, lng, radius, file] = args.as_slice() else {
        eprintln!("usage: fetch_area USER_AGENT LAT LNG RADIUS_M FILE");
        std::process::exit(2);
    };
    let center = ll(lat.parse()?, lng.parse()?);
    let area = BoundingBox::around(center, radius.parse()?);

    let overpass = Overpass::new(user_agent.as_str())?;
    let started = std::time::Instant::now();
    let graph = overpass
        .fetch_area(area, |done, total| eprintln!("{done} of {total} tiles"))
        .await?;
    eprintln!(
        "{} points and {} segments in {:.1} s",
        graph.node_count(),
        graph.segment_count(),
        started.elapsed().as_secs_f64()
    );
    let bytes = graph.to_bytes();
    std::fs::write(file, &bytes)?;
    eprintln!("wrote {} bytes to {file}", bytes.len());

    // Read it back, and route from one corner of the area to the other.
    let kept = RoadGraph::from_bytes(&std::fs::read(file)?)?;
    let (a, b) = (ll(area.south, area.west), ll(area.north, area.east));
    if let Some(route) = kept.route(a, b, Metric::Time) {
        println!(
            "corner to corner: {:.0} m in {:.0} s, from {} to {}",
            route.distance_m,
            route.duration_s,
            kept.snap(a)
                .and_then(|s| s.street)
                .unwrap_or("an unnamed street"),
            kept.snap(b)
                .and_then(|s| s.street)
                .unwrap_or("an unnamed street"),
        );
    }
    println!("Map data (c) OpenStreetMap contributors, ODbL.");
    Ok(())
}
