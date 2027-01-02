# sokkel-roads

Street graphs from OpenStreetMap, and routes over them, in memory and
offline: no routing server. You can:

- build a graph from an Overpass answer (or fetch one, with the `fetch` feature)
- keep the graph as a compact file
- find the shortest or fastest route between two points by A*
- snap a position to the nearest street
- get the name of the street at a point

Contents:

- [Quick start](#quick-start)
- [What a graph knows](#what-a-graph-knows)
- [Routes](#routes)
- [Snapping and street names](#snapping-and-street-names)
- [The file](#the-file)
- [Fetching from Overpass](#fetching-from-overpass)
- [Size and speed](#size-and-speed)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Map data](#map-data)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-roads --all-features --open`)
is the full guide, with a tested example for every part.

## Quick start

```rust
use sokkel_roads::osm::{GraphBuilder, Response};
use sokkel_roads::{Metric, RoadGraph, ll};

let json = std::fs::read("area.json")?; // an Overpass answer
let mut builder = GraphBuilder::default(); // roads for cars
builder.add(Response::from_json(&json)?.elements);
let graph: RoadGraph = builder.build();

let route = graph
    .route(ll(45.0, 7.0), ll(45.0, 7.006), Metric::Time)
    .expect("connected");
println!("{:.0} m in {:.0} s", route.distance_m, route.duration_s);

println!("at the start: {:?}", graph.street_at(ll(45.0, 7.0)));

std::fs::write("area.road", graph.to_bytes())?;
let kept = RoadGraph::from_bytes(&std::fs::read("area.road")?)?;
assert_eq!(kept.segment_count(), graph.segment_count());
```

## What a graph knows

- **Positions** have three types:
  - `LatLng`: WGS84 degrees, with haversine distance, bearing, and offsets in
    meters.
  - `Path`: a line measured by distance. It tells where a vehicle is after a
    number of meters.
  - `BoundingBox`: a box around a point. It can tell if it contains a point, and
    you can cut it into tiles.
- **Which roads**: `osm::Speeds` lists the `highway` classes that a vehicle uses
  and its speed on each, in km/h. `Speeds::car()` has OSRM's car speeds. Ways
  closed to motor vehicles, parking aisles, drive-throughs and areas are left
  out, by the same rules as the query that `osm::query` makes.
- **One-way streets**: `oneway=yes|true|1`, `-1|reverse`, `no`. Untagged
  motorways and roundabouts are one-way. Routes never go backwards on them.
- **Speeds**: the speed of the class, or the way's `maxspeed` (km/h or mph) when
  it is lower.
- **Names**: each segment keeps the `name` of its way.
- **One connected network**: `GraphBuilder::build` keeps the largest part in
  which a vehicle can drive from every point to every other point. This is the
  largest strongly connected component, so a route always exists. Tiles of an
  area are joined where they share nodes.

## Routes

`RoadGraph::route(from, to, metric)` snaps both ends to the nearest point of any
street. This can be part way along a segment, not only at a junction. It then
searches by A* for the shortest (`Metric::Distance`) or the fastest
(`Metric::Time`) route.

A `Route` has its `path`, from `from` to `to` through the streets. It also has
its `distance_m` along the streets and its `duration_s` at the speed of each
segment. `RoadGraph::path(a, b)` is the line of the shortest route, or the
straight line when there is no route.

`RoadGraph::route_avoiding(from, to, metric, avoid, within_m)` goes around
places, such as a toll gate or a closed bridge. It uses no segment within
`within_m` meters of them, except where the route starts and ends. It gives
`None` when there is no such route.

## Snapping and street names

`snap(p)` gives the nearest point of any street, its distance and the name of
the street. `street_at(p)` gives the name of the nearest named street within 120
m (`STREET_NEAR_M`). `street_near(p, meters)` takes the distance. A grid of 150
m cells lists every segment in each cell that it crosses. Thus the crate finds a
long segment, however far its ends are.

## The file

`to_bytes` and `from_bytes`, little-endian:

| Part | Contents |
|---|---|
| Header | `STRG`, the format version (`u32`, now 2), how many points, segments and names |
| Points | Latitude and longitude in millionths of a degree (`i32` each) |
| Segments | Ends (`u32` each), name index (`u32`), speed in km/h (`u8`), flags (`u8`, 1 for one-way) |
| Names | Length (`u16`) and UTF-8 |

The reader checks everything: any bytes give a graph or a `ReadError`, never a
panic. A corrupt count allocates nothing. The reader still accepts version 1
(`ROAD`, without one-way rules or speeds), as two-way at 30 km/h.
`format_version()` says which version a graph came from. Thus, if a graph does
not have what the current version keeps, an application can fetch it again.

## Fetching from Overpass

With the `fetch` feature, `fetch::Overpass` fetches an area:

- It cuts the area into tiles of 0.04 degrees and fetches one at a time.
- It tries each tile on every server in turn, in four rounds. It waits 10, 20
  and 40 seconds between the rounds.
- An answer that the server cut short is a failure, so a partial graph is never
  built. The cause can be a timeout or a lack of memory, which the server says
  in its remark.

The caller gives the `user_agent` (the HTTP header): the name of the application
and how to contact its makers. The rules of the public servers ask for this.
Fetch rarely, and keep the file. For heavy use, run your own Overpass server.

```rust
use sokkel_roads::fetch::Overpass;
use sokkel_roads::{BoundingBox, ll};

let overpass = Overpass::new("my-app/1.0 (maps@example.org)")?;
let area = BoundingBox::around(ll(48.8584, 2.2945), 2_000.0);
let graph = overpass.fetch_area(area, |done, total| eprintln!("{done}/{total}")).await?;
```

If an application records progress or traces each tile, it can loop over
`Overpass::tiles` with `Overpass::fetch_tile` and a `GraphBuilder` of its own.

## Size and speed

Measured on two real graphs (release build):

| Graph | Points | Segments | Box | In memory | Per km² | File |
|---|---|---|---|---|---|---|
| A European capital's center, all two-way | 94,000 | 97,000 | 97 km² | 7.4 MB | 77 KB | 2.1 MB |
| An Asian business district and around, with names | 50,000 | 55,000 | 92 km² | 4.2 MB | 46 KB | 1.2 MB |

This is about 80 bytes for each point, or 50 to 80 KB per km² of the box of a
dense city. A city of 1,000 km² fits in under 100 MB. For the first graph:

- It takes about 30 ms to read the file.
- A route across it takes about half a millisecond.
- It takes a few microseconds to snap a point near the streets.

The graph is read-only after it is built: share one behind an `Arc`.

## Examples

| Example | Shows |
|---|---|
| `route` | The fixture's graph, the shortest and the fastest route, the streets they take, the file (`cargo run -p sokkel-roads --example route`) |
| `fetch_area` | It fetches a real area from Overpass, saves it, reads it back and finds a route across it (`--features fetch`). Run it by hand, because it asks a public server |

The fixture, `fixtures/town.json`, is a hand-written Overpass answer of an
invented town (4 KB). It has a grid of streets, two of them one-way, a ring road
that is longer but faster, and a service road. It also has things that the
builder leaves out: a footway, a private drive, an island, and a one-way spur
with no way back.

## Features and dependencies

| Feature | Adds |
|---|---|
| `fetch` | `fetch::Overpass`, on reqwest (rustls) and tokio's timer |
| `utoipa` | An OpenAPI schema for `LatLng` |

The core needs serde and serde_json (Overpass's JSON, `LatLng` in JSON)
and nothing else.

## Map data

OpenStreetMap data is (c) OpenStreetMap contributors, under the Open Database
License. Credit OpenStreetMap where you show routes or streets from it. If you
give a graph file to others, it is a database under the same license.

## Not included

- turn restrictions and turn costs
- traffic by time of day
- ferries
- walking and cycling profiles (their access rules differ)
- routes through several stops
- isochrones
- precomputation (contraction hierarchies) for country-sized graphs
