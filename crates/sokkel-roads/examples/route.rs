//! A route across the crate's fixture, a made-up town: the graph built
//! from its OpenStreetMap extract, the shortest and the fastest route
//! between two points, the streets they take, and the graph saved and read
//! back.
//!
//! ```sh
//! cargo run -p sokkel-roads --example route
//! ```

use sokkel_roads::osm::{GraphBuilder, Response};
use sokkel_roads::{LatLng, Metric, RoadGraph, Route, ll};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let json = include_bytes!("../fixtures/town.json");
    let mut builder = GraphBuilder::default();
    builder.add(Response::from_json(json)?.elements);
    let town = builder.build();
    println!(
        "The town: {} points, {} segments, {} of them one-way.",
        town.node_count(),
        town.segment_count(),
        town.segments().filter(|s| s.one_way).count()
    );

    // From the west gate to the east gate, both by South Street: the
    // shortest route takes it, the fastest the Ring Road around the town.
    let (from, to) = (ll(45.0002, 6.9998), ll(45.0002, 7.0062));
    for metric in [Metric::Distance, Metric::Time] {
        let route = town.route(from, to, metric).ok_or("no route")?;
        println!("\nBy {metric:?}: {}", summary(&route));
        println!("  along {}", streets(&town, &route).join(", then "));
    }

    let bytes = town.to_bytes();
    let again = RoadGraph::from_bytes(&bytes)?;
    println!(
        "\nSaved in {} bytes (format version {}), read back with {} segments.",
        bytes.len(),
        again.format_version(),
        again.segment_count()
    );
    Ok(())
}

fn summary(route: &Route) -> String {
    format!(
        "{:.0} m along the streets in {:.0} s ({} points)",
        route.distance_m,
        route.duration_s,
        route.path.points().len()
    )
}

/// The streets a route takes, in order, each once where it runs on. The
/// stretches from the start to the street and from the street to the end
/// are on none.
fn streets(town: &RoadGraph, route: &Route) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for pair in route.path.points().windows(2) {
        let middle: LatLng = pair[0].lerp(pair[1], 0.5);
        let Some(name) = town.street_near(middle, 1.0) else {
            continue;
        };
        if names.last().map(String::as_str) != Some(name) {
            names.push(name.to_owned());
        }
    }
    names
}
