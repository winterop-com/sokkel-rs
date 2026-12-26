//! Street graphs from OpenStreetMap, and routes over them, in memory and
//! offline. It needs no routing server.
//!
//! An application does these steps:
//!
//! 1. It gets the streets of an area once, from Overpass or from an
//!    extract.
//! 2. It builds a [`RoadGraph`] with the name, one-way rule and speed of
//!    each street.
//! 3. It keeps the graph as a compact file, and loads it at start.
//!
//! The graph then finds the shortest or fastest route between two points
//! by A*. It snaps a position to the nearest street, and names the street
//! at a point. For a city, each takes microseconds to milliseconds.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [Positions, paths and boxes](#positions-paths-and-boxes)
//! - [Building a graph from OpenStreetMap](#building-a-graph-from-openstreetmap)
//! - [One-way streets and speeds](#one-way-streets-and-speeds)
//! - [Routes](#routes)
//! - [Snapping and street names](#snapping-and-street-names)
//! - [Saving and loading](#saving-and-loading)
//! - [Fetching from Overpass](#fetching-from-overpass)
//! - [Size and speed](#size-and-speed)
//! - [Map data and its license](#map-data-and-its-license)
//! - [Features](#features)
//! - [Not included](#not-included)
//!
//! Runnable programs are in the crate's `examples/` directory:
//!
//! - `route` (`cargo run -p sokkel-roads --example route`) finds a route
//!   across the crate's fixture.
//! - `fetch_area` (`--features fetch`) fetches a real area from Overpass
//!   and saves it. Run it by hand, because it asks a public server.
//!
//! # Quick start
//!
//! ```
//! use sokkel_roads::osm::{GraphBuilder, Response};
//! use sokkel_roads::{Metric, RoadGraph, ll};
//!
//! // An Overpass answer, here the crate's fixture: a made-up town of a
//! // few streets, some one-way, with a ring road around it.
//! let json = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json"));
//! let mut builder = GraphBuilder::default(); // roads for cars
//! builder.add(Response::from_json(json)?.elements);
//! let town: RoadGraph = builder.build();
//!
//! // The fastest route between two corners of the town.
//! let (from, to) = (ll(45.0, 7.0), ll(45.0, 7.006));
//! let route = town.route(from, to, Metric::Time).expect("connected");
//! println!("{:.0} m in {:.0} s", route.distance_m, route.duration_s);
//! assert!(route.distance_m > from.distance_m(to));
//!
//! // The street at a point, and the graph kept as bytes.
//! assert_eq!(town.street_at(ll(45.0015, 7.0030)), Some("High Street"));
//! let kept = RoadGraph::from_bytes(&town.to_bytes())?;
//! assert_eq!(kept.segment_count(), town.segment_count());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Positions, paths and boxes
//!
//! A [`LatLng`] is a WGS84 position in degrees. [`ll`] is a short way to
//! write one. It has:
//!
//! - the great-circle distance by the haversine formula
//!   ([`LatLng::distance_m`])
//! - the initial bearing ([`LatLng::bearing_to`])
//! - offsets in meters ([`LatLng::offset_m`])
//!
//! With serde, it is `{"lat": .., "lng": ..}`.
//!
//! A [`Path`] is a line through positions with its length so far at each.
//! [`Path::at`] gives the point a distance along it. Use it to move a
//! vehicle along its route. [`Path::remaining`] gives what is left of the
//! path.
//!
//! A [`BoundingBox`] is the area to fetch. [`BoundingBox::around`] makes
//! one around a point, and [`BoundingBox::contains`] says whether a point
//! is in it. [`BoundingBox::tiles`] cuts it into pieces that a public
//! server answers.
//!
//! ```
//! use sokkel_roads::{BoundingBox, Path, ll};
//!
//! let start = ll(51.5007, -0.1246);
//! let end = start.offset_m(0.0, 800.0); // 800 m east
//! assert!((start.bearing_to(end) - 90.0).abs() < 0.1);
//!
//! let path = Path::straight(start, end);
//! let halfway = path.at(path.length_m() / 2.0);
//! assert!((start.distance_m(halfway) - 400.0).abs() < 0.5);
//!
//! let area = BoundingBox::around(start, 5_000.0);
//! assert!(area.contains(end));
//! assert_eq!(area.tiles(0.04).len(), 3 * 4); // 0.09 by 0.14 degrees
//! ```
//!
//! # Building a graph from OpenStreetMap
//!
//! [`osm::query`] is the Overpass query for the roads of an area, and
//! [`osm::Response`] is its JSON answer. [`osm::GraphBuilder`] takes the
//! elements of one or more answers and builds the graph. The answers are
//! the tiles of an area. The builder joins nodes and streets that they
//! share.
//!
//! - A way is kept when the builder's [`osm::Speeds`] lists its `highway`
//!   class and it is open to motor vehicles. It must not be
//!   `access=private` or `no`, a parking aisle, a drive-through or an
//!   area. The query asks for the same. Thus an extract from a file, or
//!   one written by hand, builds the same graph as Overpass's answer.
//! - Each part of a way between two of its nodes is a segment, with the
//!   way's `name`, one-way rule and speed. Positions are rounded to the
//!   millionth of a degree, as the file keeps them.
//! - Only the largest strongly connected component of the network is kept.
//!   In that part, you can drive from every point to every other. Islands
//!   are left out. The far end of a one-way street with no way back is
//!   also left out. Thus a route exists between any two points of the
//!   graph.
//!
//! ```
//! use sokkel_roads::osm::{GraphBuilder, Response};
//!
//! let answer = Response::from_json(br#"{"elements": [
//!     {"type": "node", "id": 1, "lat": 50.0, "lon": 8.0},
//!     {"type": "node", "id": 2, "lat": 50.001, "lon": 8.0},
//!     {"type": "node", "id": 3, "lat": 50.001, "lon": 8.0015},
//!     {"type": "node", "id": 4, "lat": 50.0, "lon": 8.0015},
//!     {"type": "way", "id": 10, "nodes": [1, 2, 3, 4, 1],
//!      "tags": {"highway": "residential", "name": "Square Road", "oneway": "yes"}}
//! ]}"#)?;
//! let mut builder = GraphBuilder::default();
//! builder.add(answer.elements);
//! let square = builder.build();
//! // Around the square one way: every point reaches every other.
//! assert_eq!((square.node_count(), square.segment_count()), (4, 4));
//! assert!(square.segments().all(|s| s.one_way && s.street == Some("Square Road")));
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # One-way streets and speeds
//!
//! The `oneway` tag of its way makes a segment one-way: `yes`, `true` or
//! `1` along the way, `-1` or `reverse` against it. Without a tag,
//! OpenStreetMap's conventions apply: motorways and roundabouts are
//! one-way. `oneway=reversible` and `alternating` (one way at a time)
//! count as both ways. Routes never drive a one-way segment backwards.
//!
//! The speed of a segment is that of its class in [`osm::Speeds`], in
//! km/h. These are the speeds of real traffic. The default is OSRM's car
//! profile ([`osm::Speeds::car`]). If the way's `maxspeed`, in km/h or
//! `mph`, is lower, it is used instead. Speeds decide the fastest route
//! and the duration of every route. The shortest route ignores them.
//!
//! ```
//! use sokkel_roads::osm::{GraphBuilder, Speeds};
//!
//! // Slow residential streets, and no service roads at all.
//! let builder = GraphBuilder::new(Speeds::car().with("residential", 15).without("service"));
//! # drop(builder);
//! ```
//!
//! # Routes
//!
//! [`RoadGraph::route`] finds the best route between two positions by a
//! [`Metric`]: the shortest ([`Metric::Distance`]) or the fastest
//! ([`Metric::Time`]).
//!
//! Each end snaps to the nearest point of any street, and not only to the
//! nearest junction. Thus the route starts and ends part way along those
//! segments. A* searches between them. The straight-line distance is its
//! guide (divided by the graph's top speed, for time).
//!
//! The [`Route`] has its line, its length along the streets and how long
//! they take. The line is a [`Path`] from the first position to the second
//! through the streets. [`RoadGraph::path`] is the line of the shortest
//! route, or the straight line if there is none. A simulation can move a
//! vehicle along it.
//!
//! ```
//! # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
//! use sokkel_roads::{Metric, ll};
//!
//! // Mill Street is one-way eastbound: going west takes another street,
//! // so the route back is longer than the route there.
//! let (west, east) = (ll(45.0010, 7.0016), ll(45.0010, 7.0044));
//! let there = town.route(west, east, Metric::Distance).expect("connected");
//! let back = town.route(east, west, Metric::Distance).expect("connected");
//! assert!(there.distance_m < 250.0);
//! assert!(back.distance_m > there.distance_m + 150.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Snapping and street names
//!
//! [`RoadGraph::snap`] gives the nearest point of any street to a
//! position, how far it is, and the name of the street.
//! [`RoadGraph::street_at`] gives the name of the named street that passes
//! closest to a point, within [`STREET_NEAR_M`] (120 m). Use it to name a
//! place picked on a map. [`RoadGraph::street_near`] takes the distance.
//!
//! Both search a grid of 150 m cells. Every segment is listed in each cell
//! that it crosses. Thus a long segment that passes under a point is
//! found, however far its ends are.
//!
//! ```
//! # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
//! use sokkel_roads::ll;
//!
//! let picked = ll(45.0020, 7.0022).offset_m(-25.0, 0.0);
//! assert_eq!(town.street_at(picked), Some("Market Street"));
//! let snap = town.snap(picked).expect("streets");
//! assert!((snap.distance_m - 25.0).abs() < 1.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Saving and loading
//!
//! [`RoadGraph::to_bytes`] writes the graph in a compact binary format
//! with a version header. [`RoadGraph::from_bytes`] reads it back and
//! checks everything. Any bytes give a graph or a [`ReadError`], never a
//! panic.
//!
//! The file of a city is a few megabytes. You can read it in a fraction of
//! a second, but it takes minutes to fetch it. The application chooses
//! where to keep it, and when to fetch it again.
//!
//! The version of the format is [`FORMAT_VERSION`]. Graphs in older
//! versions are still read. [`RoadGraph::format_version`] says which
//! version a graph came from. Thus an application can fetch a graph again
//! if it does not have what newer versions keep.
//!
//! ```
//! # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
//! use sokkel_roads::{FORMAT_VERSION, RoadGraph};
//!
//! let file = std::env::temp_dir().join("sokkel-roads-guide.road");
//! std::fs::write(&file, town.to_bytes())?;
//! let kept = RoadGraph::from_bytes(&std::fs::read(&file)?)?;
//! assert_eq!(kept.format_version(), FORMAT_VERSION);
//! # std::fs::remove_file(&file)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Fetching from Overpass
//!
//! With the `fetch` feature, [`fetch::Overpass`] fetches an area from
//! Overpass servers. It cuts the area into tiles
//! ([`fetch::DEFAULT_TILE_DEG`], 0.04 degrees), and fetches one tile at a
//! time. It tries each tile on every server in turn, round after round,
//! and doubles the wait each time. A server can cut an answer short (a
//! timeout, or no more memory) and say so in its remark. Such an answer
//! counts as a failure.
//!
//! The caller gives the `user_agent` (the HTTP header). It names the
//! application and how to reach its makers, as the rules of the public
//! servers ask.
//!
//! [`fetch::Overpass::fetch_area`] does all of this. An application can
//! also record its progress, or trace each tile. For that, it loops over
//! [`fetch::Overpass::tiles`] with [`fetch::Overpass::fetch_tile`] and a
//! [`osm::GraphBuilder`] of its own.
//!
//! ```no_run
//! # #[cfg(feature = "fetch")]
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use sokkel_roads::{BoundingBox, ll};
//! use sokkel_roads::fetch::Overpass;
//!
//! let overpass = Overpass::new("street-map-example/0.1 (maps@example.org)")?;
//! let area = BoundingBox::around(ll(48.8584, 2.2945), 2_000.0);
//! let graph = overpass
//!     .fetch_area(area, |done, total| eprintln!("{done} of {total} tiles"))
//!     .await?;
//! std::fs::write("area.road", graph.to_bytes())?;
//! # Ok(()) }
//! ```
//!
//! It takes a second or more of CPU to build the graph of a large area. In
//! an async server, run [`osm::GraphBuilder::build`] on a blocking thread.
//! Do the same with [`RoadGraph::from_bytes`] of a big file.
//!
//! # Size and speed
//!
//! In memory, a graph keeps:
//!
//! - for each point, its position and projection (28 bytes with its row of
//!   arcs)
//! - for each segment, 20 bytes
//! - for each direction in which a segment can be driven, 8 bytes
//! - its names
//! - the grid, in which most segments are in one or two cells
//!
//! These are measurements of two real graphs (release build, Apple
//! M-series):
//!
//! | Graph | Points | Segments | Box | In memory | Per km² | File |
//! |---|---|---|---|---|---|---|
//! | A European capital's center, all two-way | 94,000 | 97,000 | 97 km² | 7.4 MB | 77 KB | 2.1 MB |
//! | An Asian business district and around, with names | 50,000 | 55,000 | 92 km² | 4.2 MB | 46 KB | 1.2 MB |
//!
//! Thus a dense city takes about 80 bytes a point, or 50 to 80 KB of
//! memory per km² of its box. A city of 1,000 km² fits in under 100 MB.
//! One-way streets take less (one arc instead of two).
//!
//! It takes about 30 ms to read the first file, and about half a
//! millisecond to find a route across it. To snap a point to a street
//! takes a few microseconds near the streets. It takes more for a point
//! kilometers away, because the search goes outwards. The graph is
//! read-only after it is built, so one copy behind an `Arc` serves every
//! thread.
//!
//! # Map data and its license
//!
//! The data comes from OpenStreetMap, (c) OpenStreetMap contributors,
//! under the Open Database License (ODbL). If an application shows routes
//! or streets from it, it must credit OpenStreetMap where it shows them.
//! If it gives a graph file to others, that file is a database under the
//! same license.
//!
//! # Features
//!
//! | Feature | Adds |
//! |---|---|
//! | `fetch` | [`fetch`]: the Overpass client (reqwest with rustls, tokio's timer) |
//! | `utoipa` | An OpenAPI schema for [`LatLng`] |
//!
//! # Not included
//!
//! - turn restrictions (such as no left turn) and turn costs
//! - traffic by the time of day
//! - ferries
//! - routes for walking or cycling. The access rules of their profiles
//!   differ from those of cars, and [`osm::Speeds`] only chooses classes.
//! - routes through several stops, and isochrones
//! - contraction hierarchies or other precomputation for country-sized
//!   graphs. A* over a city is fast enough.

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown,
    // Coordinate maths and the compact format convert between floats and
    // integers on purpose (degrees to meters, f64 to f32, indexes to u32).
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    clippy::many_single_char_names
)]

#[cfg(feature = "fetch")]
pub mod fetch;
mod format;
mod graph;
pub mod osm;
mod position;

pub use format::{FORMAT_VERSION, ReadError};
pub use graph::{FALLBACK_SPEED_KMH, Metric, RoadGraph, Route, STREET_NEAR_M, Segment, Snap};
pub use position::{BoundingBox, EARTH_RADIUS_M, LatLng, Path, ll};
