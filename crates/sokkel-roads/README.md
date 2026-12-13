# sokkel-roads

Street graphs from OpenStreetMap, and routes over them, in memory and
offline: no routing server. Build a graph from an Overpass answer (or
fetch one, with the `fetch` feature), keep it as a compact file, and find
the shortest or fastest route between two points by A*, snap a position to
the nearest street, and name the street at a point.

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

- **Positions**: `LatLng` (WGS84 degrees; haversine distance, bearing,
  offsets in meters), `Path` (a line walked by distance: where a vehicle is
  after so many meters), `BoundingBox` (around a point, contains, cut into
  tiles).
- **Which roads**: `osm::Speeds` lists the `highway` classes a vehicle uses
  and its speed on each, in km/h; `Speeds::car()` has OSRM's car speeds.
  Ways closed to motor vehicles, parking aisles, drive-throughs and areas
  are left out, by the same rules as the query `osm::query` makes.
- **One-way streets**: `oneway=yes|true|1`, `-1|reverse`, `no`; untagged
  motorways and roundabouts are one-way. Routes never drive them backwards.
- **Speeds**: the class's speed, or the way's `maxspeed` (km/h or mph) when
  lower.
- **Names**: each segment keeps its way's `name`.
- **One connected network**: `GraphBuilder::build` keeps the largest part in
  which every point can be driven to from every other (the largest strongly
  connected component), so a route always exists. Tiles of an area are
  joined where they share nodes.

## Routes

`RoadGraph::route(from, to, metric)` snaps both ends to the nearest point of
any street (part way along a segment, not only at junctions), then searches
by A* for the shortest (`Metric::Distance`) or the fastest (`Metric::Time`)
route. A `Route` has its `path` (from `from` to `to` through the streets),
its `distance_m` along the streets and its `duration_s` at each segment's
speed. `RoadGraph::path(a, b)` is the shortest route's line, or the straight
line when there is none.

## Snapping and street names

`snap(p)` gives the nearest point of any street, its distance and the
street's name. `street_at(p)` names the named street passing closest within
120 m (`STREET_NEAR_M`); `street_near(p, meters)` takes the distance. A grid
of 150 m cells lists every segment in each cell it crosses, so a long
segment is found however far its ends are.

## The file

`to_bytes` and `from_bytes`, little-endian:

| Part | Contents |
|---|---|
| Header | `STRG`, the format version (`u32`, now 2), how many points, segments and names |
| Points | Latitude and longitude in millionths of a degree (`i32` each) |
| Segments | Ends (`u32` each), name index (`u32`), speed in km/h (`u8`), flags (`u8`, 1 for one-way) |
| Names | Length (`u16`) and UTF-8 |

Reading checks everything: any bytes give a graph or a `ReadError`, never a
panic, and a corrupt count allocates nothing. Version 1 (`ROAD`, without
one-way rules or speeds) is still read, two-way at 30 km/h;
`format_version()` says which version a graph came from, so an application
can fetch again a graph that lacks what the current version keeps.

## Fetching from Overpass

With the `fetch` feature, `fetch::Overpass` fetches an area: cut into tiles
of 0.04 degrees, one at a time, each tried on every server in turn, in four
rounds with waits of 10, 20 and 40 seconds between them. An answer the
server cut short (a timeout or running out of memory, said in its remark) is
a failure, so a partial graph is never built. The caller gives the
`user_agent` (the HTTP header): the application's name and how to reach
its makers, as the public servers' rules ask. Fetch rarely, keep the file, and run your own Overpass
server for heavy use.

```rust
use sokkel_roads::fetch::Overpass;
use sokkel_roads::{BoundingBox, ll};

let overpass = Overpass::new("my-app/1.0 (maps@example.org)")?;
let area = BoundingBox::around(ll(48.8584, 2.2945), 2_000.0);
let graph = overpass.fetch_area(area, |done, total| eprintln!("{done}/{total}")).await?;
```

An application that records progress or traces each tile loops over
`Overpass::tiles` with `Overpass::fetch_tile` and a `GraphBuilder` of its
own.

## Size and speed

Measured on two real graphs (release build):

| Graph | Points | Segments | Box | In memory | Per km² | File |
|---|---|---|---|---|---|---|
| A European capital's center, all two-way | 94,000 | 97,000 | 97 km² | 7.4 MB | 77 KB | 2.1 MB |
| An Asian business district and around, with names | 50,000 | 55,000 | 92 km² | 4.2 MB | 46 KB | 1.2 MB |

About 80 bytes a point, or 50 to 80 KB per km² of a dense city's box: a
city of 1,000 km² fits in under 100 MB. Reading the first file takes about
30 ms, a route across it about half a millisecond, snapping a point near
the streets a few microseconds. The graph is read-only once built: share
one behind an `Arc`.

## Examples

| Example | Shows |
|---|---|
| `route` | The fixture's graph, the shortest and the fastest route, the streets they take, the file (`cargo run -p sokkel-roads --example route`) |
| `fetch_area` | Fetching a real area from Overpass, saving it, reading it back and routing across it (`--features fetch`; run by hand, it asks a public server) |

The fixture, `fixtures/town.json`, is a hand-written Overpass answer of a
made-up town (4 KB): a grid of streets, two of them one-way, a ring road
that is longer but faster, a service road, and things the builder leaves
out (a footway, a private drive, an island, a one-way spur with no way
back).

## Features and dependencies

| Feature | Adds |
|---|---|
| `fetch` | `fetch::Overpass`, on reqwest (rustls) and tokio's timer |
| `utoipa` | An OpenAPI schema for `LatLng` |

The core needs serde and serde_json (Overpass's JSON, `LatLng` in JSON)
and nothing else.

## Map data

OpenStreetMap data is (c) OpenStreetMap contributors, under the Open
Database License. Credit OpenStreetMap where routes or streets from it are
shown; a graph file handed out is a database under the same license.

## Not included

Turn restrictions and turn costs, traffic by time of day, ferries, walking
and cycling profiles (their access rules differ), routes through several
stops, isochrones, and precomputation (contraction hierarchies) for
country-sized graphs.
