//! The street graph: its segments, a grid for finding what is near a
//! point, snapping to the nearest street, and routes by A*.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::position::{LatLng, Path};

/// Meters per degree of latitude. Longitude is scaled at the graph's own
/// latitude: a flat projection accurate to well under a percent across a
/// city.
const M_PER_LAT: f64 = 111_320.0;

/// The side of a cell of the grid that finds the segments near a point, in
/// meters.
const CELL_M: f64 = 150.0;

/// Marks a segment without a street name.
pub(crate) const NO_NAME: u32 = u32::MAX;

/// How near a point must be to a named street, in meters, for
/// [`RoadGraph::street_at`] to give its name.
pub const STREET_NEAR_M: f64 = 120.0;

/// The speed assumed, in km/h, for segments of a graph saved in format
/// version 1, which kept no speeds.
pub const FALLBACK_SPEED_KMH: u8 = 30;

/// A segment as the builder and the file give it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RawSegment {
    pub from: u32,
    pub to: u32,
    pub name: u32,
    pub kmh: u8,
    /// Whether it may be driven only from `from` to `to`.
    pub one_way: bool,
}

/// A segment with its projected length.
#[derive(Clone, Copy)]
struct Seg {
    raw: RawSegment,
    len: f32,
}

impl Seg {
    fn mps(&self) -> f32 {
        f32::from(self.raw.kmh) / 3.6
    }
}

/// How routes are measured.
///
/// ```
/// use sokkel_roads::Metric;
///
/// assert_ne!(Metric::Distance, Metric::Time);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Metric {
    /// The shortest route: the fewest meters.
    Distance,
    /// The fastest route: the fewest seconds, at each segment's speed.
    Time,
}

/// A route along the streets, from [`RoadGraph::route`].
///
/// ```
/// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
/// use sokkel_roads::{Metric, ll};
///
/// let (a, b) = (ll(45.0004, 7.0001), ll(45.0030, 7.0059));
/// let route = town.route(a, b, Metric::Distance).expect("connected");
/// assert_eq!(route.path.first(), a);
/// assert_eq!(route.path.last(), b);
/// assert!(route.distance_m > a.distance_m(b));
/// assert!(route.duration_s > 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// Its line: the start, where it meets the street, the street's
    /// points, where it leaves the street, and the end.
    pub path: Path,
    /// Its length along the streets, in meters, from where it meets them
    /// to where it leaves them. The length of the path itself also has the
    /// two short parts off the street.
    pub distance_m: f64,
    /// How long the streets take, in seconds, at the speed of each
    /// segment.
    pub duration_s: f64,
}

/// The point of the streets nearest to a position, from
/// [`RoadGraph::snap`].
///
/// ```
/// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
/// use sokkel_roads::ll;
///
/// // 30 m south of Market Street.
/// let p = ll(45.0020, 7.0022).offset_m(-30.0, 0.0);
/// let snap = town.snap(p).expect("the town has streets");
/// assert!((snap.distance_m - 30.0).abs() < 1.0);
/// assert_eq!(snap.street, Some("Market Street"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snap<'a> {
    /// The nearest point on a street.
    pub point: LatLng,
    /// How far it is from the position, in meters.
    pub distance_m: f64,
    /// The street's name, when it has one.
    pub street: Option<&'a str>,
    segment: u32,
    /// How far along the segment the point is, from 0 at its `from` end to
    /// 1 at its `to` end.
    t: f32,
}

/// One segment of a street, from [`RoadGraph::segments`]. It is between
/// two points where the street meets another street or bends.
///
/// ```
/// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
/// let mill = town
///     .segments()
///     .find(|s| s.street == Some("Mill Street"))
///     .expect("a segment of Mill Street");
/// assert!(mill.one_way); // eastbound only
/// assert!(mill.to.lng > mill.from.lng);
/// assert_eq!(mill.speed_kmh, 25);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment<'a> {
    /// One end. A one-way segment is driven from here.
    pub from: LatLng,
    /// The other end. A one-way segment is driven to here.
    pub to: LatLng,
    /// Its street's name, when it has one.
    pub street: Option<&'a str>,
    /// Its length in meters.
    pub length_m: f64,
    /// The speed on it, in km/h.
    pub speed_kmh: u8,
    /// Whether it may be driven only from `from` to `to`.
    pub one_way: bool,
}

/// A street graph. It has the points where streets meet or bend, and the
/// segments of street between them, with their names, one-way rules and
/// speeds. A grid finds the segments near a point.
///
/// [`osm::GraphBuilder`](crate::osm::GraphBuilder) builds it from
/// OpenStreetMap, or [`RoadGraph::from_bytes`] reads it from bytes. It
/// never changes after that. Thus threads can share one graph
/// (`Arc<RoadGraph>`).
///
/// ```
/// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
/// use sokkel_roads::{RoadGraph, ll};
///
/// // `town` is the crate's fixture, a made-up town of a few streets.
/// assert!(town.node_count() > 20);
/// assert_eq!(town.street_at(ll(45.0010, 7.0022)), Some("Mill Street"));
/// let path = town.path(ll(45.0004, 7.0001), ll(45.0030, 7.0059));
/// assert!(path.points().len() > 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct RoadGraph {
    pos: Vec<LatLng>,
    /// Projected positions in meters east and north of `origin`.
    xy: Vec<(f32, f32)>,
    origin: LatLng,
    /// Meters per degree of longitude at the graph's latitude.
    m_per_lng: f64,
    segs: Vec<Seg>,
    names: Vec<String>,
    has_names: bool,
    version: u32,
    /// The arcs out of each node in compressed rows: node `i`'s are
    /// `arc_to[off[i]..off[i + 1]]`, along the segments `arc_seg[..]`.
    off: Vec<u32>,
    arc_to: Vec<u32>,
    arc_seg: Vec<u32>,
    /// The segments passing through each cell of the grid.
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// The grid's extent: the lowest and highest cell on each axis.
    extent: ((i32, i32), (i32, i32)),
    /// The highest speed in the graph, in meters per second, for the A*
    /// guide of the fastest route.
    top_mps: f32,
}

#[derive(PartialEq)]
struct Item {
    f: f32,
    g: f32,
    node: u32,
}

impl Eq for Item {}

impl Ord for Item {
    // A min-heap on `f`.
    fn cmp(&self, o: &Item) -> Ordering {
        o.f.total_cmp(&self.f).then(o.node.cmp(&self.node))
    }
}

impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Item) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

fn cell(x: f64, y: f64) -> (i32, i32) {
    ((x / CELL_M).floor() as i32, (y / CELL_M).floor() as i32)
}

/// The point of the segment from `a` to `b` nearest to `p`, as how far
/// along it is (0 to 1), and its distance from `p`; all projected.
fn to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (x, y) = (a.0 + t * dx, a.1 + t * dy);
    (t, ((p.0 - x).powi(2) + (p.1 - y).powi(2)).sqrt())
}

fn dist(p: (f32, f32), q: (f32, f32)) -> f32 {
    ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
}

impl RoadGraph {
    /// The graph of `pos` and `segments`, whose ends index into `pos` and
    /// names into `names` (checked by the caller).
    pub(crate) fn from_parts(
        pos: Vec<LatLng>,
        segments: Vec<RawSegment>,
        names: Vec<String>,
        version: u32,
        has_names: bool,
    ) -> RoadGraph {
        let n = pos.len();
        // Projected around the graph's middle, at its mean latitude to the
        // hundredth of a degree.
        let mean = |f: fn(&LatLng) -> f64| pos.iter().map(f).sum::<f64>() / n.max(1) as f64;
        let origin = LatLng {
            lat: (mean(|p| p.lat) * 100.0).round() / 100.0,
            lng: (mean(|p| p.lng) * 100.0).round() / 100.0,
        };
        let m_per_lng = M_PER_LAT * origin.lat.to_radians().cos();
        let mut graph = RoadGraph {
            xy: Vec::new(),
            origin,
            m_per_lng,
            segs: Vec::new(),
            names,
            has_names,
            version,
            off: vec![0; n + 1],
            arc_to: Vec::new(),
            arc_seg: Vec::new(),
            grid: HashMap::new(),
            extent: ((0, 0), (0, 0)),
            top_mps: 1.0,
            pos,
        };
        graph.xy = graph
            .pos
            .iter()
            .map(|&p| {
                let (x, y) = graph.project(p);
                (x as f32, y as f32)
            })
            .collect();
        graph.segs = segments
            .into_iter()
            .map(|raw| Seg {
                raw,
                len: dist(graph.xy[raw.from as usize], graph.xy[raw.to as usize]),
            })
            .collect();
        graph.top_mps = graph.segs.iter().map(Seg::mps).fold(1.0, f32::max);
        // The arcs: each segment forward, and back unless it is one-way.
        let mut arcs: Vec<(u32, u32, u32)> = Vec::with_capacity(graph.segs.len() * 2);
        for (i, s) in graph.segs.iter().enumerate() {
            arcs.push((s.raw.from, s.raw.to, i as u32));
            if !s.raw.one_way {
                arcs.push((s.raw.to, s.raw.from, i as u32));
            }
        }
        arcs.sort_unstable();
        for &(a, _, _) in &arcs {
            graph.off[a as usize + 1] += 1;
        }
        for i in 0..n {
            graph.off[i + 1] += graph.off[i];
        }
        graph.arc_to = arcs.iter().map(|a| a.1).collect();
        graph.arc_seg = arcs.iter().map(|a| a.2).collect();
        graph.index();
        graph
    }

    /// Put each segment in every cell of the grid it passes through:
    /// sampled every half cell, so every point of it is within a cell of
    /// one it is listed in, however long it is.
    fn index(&mut self) {
        let mut lo = (i32::MAX, i32::MAX);
        let mut hi = (i32::MIN, i32::MIN);
        for (i, s) in self.segs.iter().enumerate() {
            let (a, b) = (self.xy[s.raw.from as usize], self.xy[s.raw.to as usize]);
            let steps = (f64::from(s.len) / (CELL_M / 2.0)).ceil().max(1.0) as u32;
            let mut last = None;
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                let c = cell(
                    f64::from(a.0 + (b.0 - a.0) * t),
                    f64::from(a.1 + (b.1 - a.1) * t),
                );
                if last == Some(c) {
                    continue;
                }
                last = Some(c);
                let members = self.grid.entry(c).or_default();
                if members.last() != Some(&(i as u32)) {
                    members.push(i as u32);
                }
                lo = (lo.0.min(c.0), lo.1.min(c.1));
                hi = (hi.0.max(c.0), hi.1.max(c.1));
            }
        }
        for list in self.grid.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        self.extent = (lo, hi);
    }

    fn project(&self, p: LatLng) -> (f64, f64) {
        (
            (p.lng - self.origin.lng) * self.m_per_lng,
            (p.lat - self.origin.lat) * M_PER_LAT,
        )
    }

    pub(crate) fn raw_parts(&self) -> (&[LatLng], impl Iterator<Item = RawSegment>, &[String]) {
        (&self.pos, self.segs.iter().map(|s| s.raw), &self.names)
    }

    /// How many points the graph has: where streets meet or bend.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// assert_eq!(town.node_count(), 23);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn node_count(&self) -> usize {
        self.pos.len()
    }

    /// How many segments of street join them.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// assert_eq!(town.segment_count(), town.segments().count());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn segment_count(&self) -> usize {
        self.segs.len()
    }

    /// Whether the graph knows the names of its streets. A graph that was
    /// saved without them does not (format version 1 allowed that).
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// assert!(town.has_names());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn has_names(&self) -> bool {
        self.has_names
    }

    /// The version of the file format that the graph was read from, or
    /// [`FORMAT_VERSION`](crate::FORMAT_VERSION) for one built here. A
    /// graph from version 1 has no one-way streets and one speed
    /// ([`FALLBACK_SPEED_KMH`]). An application can fetch it again.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// assert_eq!(town.format_version(), sokkel_roads::FORMAT_VERSION);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn format_version(&self) -> u32 {
        self.version
    }

    /// Every segment once, to draw the network or to count it.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// let total_m: f64 = town.segments().map(|s| s.length_m).sum();
    /// assert!((4_000.0..6_000.0).contains(&total_m), "{total_m}");
    /// let one_way = town.segments().filter(|s| s.one_way).count();
    /// assert_eq!(one_way, 7); // Mill Street and Baker Lane
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn segments(&self) -> impl ExactSizeIterator<Item = Segment<'_>> + '_ {
        self.segs.iter().map(|s| {
            let (from, to) = (self.pos[s.raw.from as usize], self.pos[s.raw.to as usize]);
            Segment {
                from,
                to,
                street: self.name_of(s.raw.name),
                length_m: from.distance_m(to),
                speed_kmh: s.raw.kmh,
                one_way: s.raw.one_way,
            }
        })
    }

    fn name_of(&self, ix: u32) -> Option<&str> {
        self.names.get(ix as usize).map(String::as_str)
    }

    /// The nearest segment to `p` that `keep` accepts, within `within_m`
    /// if given: the segment, how far along it, and the distance.
    fn nearest_segment(
        &self,
        p: LatLng,
        within_m: Option<f64>,
        keep: impl Fn(&Seg) -> bool,
    ) -> Option<(u32, f32, f32)> {
        if self.segs.is_empty() || !p.is_valid() {
            return None;
        }
        let (x, y) = self.project(p);
        let pxy = (x as f32, y as f32);
        let (cx, cy) = cell(x, y);
        // Past this ring there is no cell of the grid.
        let ((lx, ly), (hx, hy)) = self.extent;
        let mut last = (cx - lx)
            .abs()
            .max((hx - cx).abs())
            .max((cy - ly).abs().max((hy - cy).abs()))
            + 1;
        if let Some(m) = within_m {
            last = last.min(((m / CELL_M).floor() as i32).saturating_add(2));
        }
        let mut best: Option<(u32, f32, f32)> = None;
        let visit = |gx: i32, gy: i32, best: &mut Option<(u32, f32, f32)>| {
            for &i in self.grid.get(&(gx, gy)).into_iter().flatten() {
                let s = &self.segs[i as usize];
                if !keep(s) {
                    continue;
                }
                let (a, b) = (self.xy[s.raw.from as usize], self.xy[s.raw.to as usize]);
                let (t, d) = to_segment(pxy, a, b);
                if best.is_none_or(|(bi, _, bd)| d.total_cmp(&bd).then(i.cmp(&bi)).is_lt()) {
                    *best = Some((i, t, d));
                }
            }
        };
        for r in 0..=last {
            // The ring's border, clipped to the grid, so rings far outside
            // it cost nothing.
            let (x0, x1) = ((cx - r).max(lx), (cx + r).min(hx));
            let (y0, y1) = ((cy - r).max(ly), (cy + r).min(hy));
            if x0 <= x1 && y0 <= y1 {
                for gx in [cx - r, cx + r] {
                    if (lx..=hx).contains(&gx) {
                        for gy in y0..=y1 {
                            visit(gx, gy, &mut best);
                        }
                    }
                    if r == 0 {
                        break;
                    }
                }
                if r > 0 {
                    for gy in [cy - r, cy + r] {
                        if (ly..=hy).contains(&gy) {
                            for gx in x0.max(cx - r + 1)..=x1.min(cx + r - 1) {
                                visit(gx, gy, &mut best);
                            }
                        }
                    }
                }
            }
            // A segment not seen yet is at least `(r - 1) * CELL_M` away.
            if let Some((_, _, d)) = best
                && f64::from(d) <= f64::from(r - 1) * CELL_M
            {
                break;
            }
        }
        let best = best?;
        match within_m {
            Some(m) if f64::from(best.2) > m => None,
            _ => Some(best),
        }
    }

    fn snap_of(&self, p: LatLng, (seg, t, _): (u32, f32, f32)) -> Snap<'_> {
        let s = &self.segs[seg as usize];
        let point = self.pos[s.raw.from as usize].lerp(self.pos[s.raw.to as usize], f64::from(t));
        Snap {
            point,
            distance_m: p.distance_m(point),
            street: self.name_of(s.raw.name),
            segment: seg,
            t,
        }
    }

    /// The nearest point of any street to `p`, at any distance. Use it for
    /// a position picked on a map, or a GPS fix. `None` only for a graph
    /// without streets, or a position that is not on the earth.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::ll;
    ///
    /// // A field 2 km north of the town is 2 km from its streets.
    /// let far = ll(45.0030, 7.0030).offset_m(2_000.0, 0.0);
    /// let snap = town.snap(far).expect("streets");
    /// assert!((snap.distance_m - 2_000.0).abs() < 5.0);
    /// assert!(town.snap(ll(f64::NAN, 0.0)).is_none());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn snap(&self, p: LatLng) -> Option<Snap<'_>> {
        let near = self.nearest_segment(p, None, |_| true)?;
        Some(self.snap_of(p, near))
    }

    /// `p` moved onto the nearest street: the point of
    /// [`RoadGraph::snap`], or `p` itself for a graph without streets. Use
    /// it to place something that moves along the streets.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::ll;
    ///
    /// let p = ll(45.0007, 7.0022); // in the middle of a block
    /// let on = town.on_street(p);
    /// assert!(town.snap(on).expect("streets").distance_m < 0.01);
    /// assert!((on.distance_m(p) - town.snap(p).expect("streets").distance_m).abs() < 0.01);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn on_street(&self, p: LatLng) -> LatLng {
        self.snap(p).map_or(p, |s| s.point)
    }

    /// The name of the street at `p`. It is the named segment that passes
    /// closest, within [`STREET_NEAR_M`]. `None` far from any named
    /// street, or for a graph without names.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::ll;
    ///
    /// assert_eq!(town.street_at(ll(45.0015, 7.0030)), Some("High Street"));
    /// assert_eq!(town.street_at(ll(45.0300, 7.0030)), None); // 3 km out
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn street_at(&self, p: LatLng) -> Option<&str> {
        self.street_near(p, STREET_NEAR_M)
    }

    /// The name of the named street that passes closest to `p`, within
    /// `within_m` meters. Every segment is listed in each cell of the grid
    /// that it crosses. Thus a long one that passes under `p` is found,
    /// even far from its ends.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::ll;
    ///
    /// // 40 m south of South Street: on it within 50 m, not within 30 m.
    /// let p = ll(45.0, 7.0022).offset_m(-40.0, 0.0);
    /// assert_eq!(town.street_near(p, 50.0), Some("South Street"));
    /// assert_eq!(town.street_near(p, 30.0), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn street_near(&self, p: LatLng, within_m: f64) -> Option<&str> {
        let (seg, _, _) = self.nearest_segment(p, Some(within_m), |s| s.raw.name != NO_NAME)?;
        self.name_of(self.segs[seg as usize].raw.name)
    }

    /// The best route from `from` to `to` along the streets, by `metric`.
    /// Each end snaps to its nearest street ([`RoadGraph::snap`]). A* then
    /// searches the segments, and obeys one-way streets.
    ///
    /// `None` for a graph without streets, or when the snapped ends are
    /// not connected. The second never occurs in a graph built here, which
    /// keeps one connected part.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::{Metric, ll};
    ///
    /// // From the south-west corner of the town to its south-east corner:
    /// // the shortest route takes South Street, the fastest the Ring Road
    /// // around it.
    /// let (a, b) = (ll(45.0, 7.0), ll(45.0, 7.006));
    /// let short = town.route(a, b, Metric::Distance).expect("connected");
    /// let fast = town.route(a, b, Metric::Time).expect("connected");
    /// assert!(short.distance_m < fast.distance_m);
    /// assert!(fast.duration_s < short.duration_s);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn route(&self, from: LatLng, to: LatLng, metric: Metric) -> Option<Route> {
        self.route_without(from, to, metric, &HashSet::new())
    }

    /// The best route from `from` to `to`, as [`RoadGraph::route`], that
    /// uses no street segment within `within_m` meters of a place in
    /// `avoid`. Use it to go around a toll gate or a closed bridge.
    ///
    /// The segments where the route starts and ends are always used. Thus a
    /// route from a place beside an avoided one can still pass it: measure
    /// the route if that matters.
    ///
    /// `None` when there is no such route, and when [`RoadGraph::route`]
    /// gives none.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::{Metric, ll};
    ///
    /// let (a, b) = (ll(45.0, 7.0), ll(45.0, 7.006));
    /// let short = town.route(a, b, Metric::Distance).expect("connected");
    /// let gate = short.path.at(short.distance_m / 2.0);
    /// let around = town
    ///     .route_avoiding(a, b, Metric::Distance, &[gate], 10.0)
    ///     .expect("another way");
    /// assert!(around.distance_m > short.distance_m);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn route_avoiding(
        &self,
        from: LatLng,
        to: LatLng,
        metric: Metric,
        avoid: &[LatLng],
        within_m: f64,
    ) -> Option<Route> {
        let mut closed = HashSet::new();
        for &p in avoid {
            self.close_near(p, within_m, &mut closed);
        }
        self.route_without(from, to, metric, &closed)
    }

    /// Put the segments within `within_m` meters of `p` into `closed`.
    fn close_near(&self, p: LatLng, within_m: f64, closed: &mut HashSet<u32>) {
        if !p.is_valid() || within_m.is_nan() || within_m < 0.0 {
            return;
        }
        let (x, y) = self.project(p);
        let pxy = (x as f32, y as f32);
        let (low, high) = (
            cell(x - within_m, y - within_m),
            cell(x + within_m, y + within_m),
        );
        // No further than the grid, so a large distance costs no more.
        let ((lx, ly), (hx, hy)) = self.extent;
        for gx in low.0.max(lx)..=high.0.min(hx) {
            for gy in low.1.max(ly)..=high.1.min(hy) {
                for &i in self.grid.get(&(gx, gy)).into_iter().flatten() {
                    let s = &self.segs[i as usize];
                    let (a, b) = (self.xy[s.raw.from as usize], self.xy[s.raw.to as usize]);
                    if f64::from(to_segment(pxy, a, b).1) <= within_m {
                        closed.insert(i);
                    }
                }
            }
        }
    }

    /// The best route between two places that uses no segment in `closed`,
    /// except where it starts and ends.
    fn route_without(
        &self,
        from: LatLng,
        to: LatLng,
        metric: Metric,
        closed: &HashSet<u32>,
    ) -> Option<Route> {
        let start = self.snap(from)?;
        let end = self.snap(to)?;
        let pieces = self.search(&start, &end, metric, closed)?;
        let mut pts = vec![from];
        let (mut distance_m, mut duration_s) = (0.0, 0.0);
        for &(a, b, seg) in &pieces {
            let d = a.distance_m(b);
            distance_m += d;
            duration_s += d / f64::from(self.segs[seg as usize].mps());
            for q in [a, b] {
                if pts.last() != Some(&q) {
                    pts.push(q);
                }
            }
        }
        if pieces.is_empty() {
            pts.push(start.point);
        }
        if pts.last() != Some(&to) {
            pts.push(to);
        }
        Some(Route {
            path: Path::through(pts)?,
            distance_m,
            duration_s,
        })
    }

    /// The line of the shortest route from `a` to `b` (see
    /// [`RoadGraph::route`]), or the straight line when there is none. Use
    /// it to move something along the streets.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::{Path, ll};
    ///
    /// let (a, b) = (ll(45.0004, 7.0001), ll(45.0030, 7.0059));
    /// let by_road = town.path(a, b);
    /// assert!(by_road.length_m() > Path::straight(a, b).length_m());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn path(&self, a: LatLng, b: LatLng) -> Path {
        self.route(a, b, Metric::Distance)
            .map_or_else(|| Path::straight(a, b), |r| r.path)
    }

    /// The cost of driving `part` (0 to 1) of segment `seg`.
    fn cost(&self, seg: u32, part: f32, metric: Metric) -> f32 {
        let s = &self.segs[seg as usize];
        let m = s.len * part;
        match metric {
            Metric::Distance => m,
            Metric::Time => m / s.mps(),
        }
    }

    /// The pieces of the best route between two snapped points, each a
    /// stretch of one segment. It goes along no segment in `closed`, except
    /// those of the two points.
    fn search(
        &self,
        start: &Snap<'_>,
        end: &Snap<'_>,
        metric: Metric,
        closed: &HashSet<u32>,
    ) -> Option<Vec<(LatLng, LatLng, u32)>> {
        let (ss, es) = (
            &self.segs[start.segment as usize],
            &self.segs[end.segment as usize],
        );
        // Both on one segment, in a direction it may be driven: straight
        // along it. Nothing is shorter; going round by faster roads can be
        // quicker, so for time the search below may still beat it.
        let direct = (start.segment == end.segment && (end.t >= start.t || !ss.raw.one_way))
            .then(|| self.cost(start.segment, (end.t - start.t).abs(), metric));
        if direct.is_some() && metric == Metric::Distance {
            return Some(vec![(start.point, end.point, start.segment)]);
        }
        let n = self.pos.len();
        let target = n as u32; // a node beyond the graph: the end itself
        // Into the graph from the start: to the segment's `to` end, and to
        // its `from` end unless one-way (or the start is at that end).
        let mut sources = vec![(ss.raw.to, self.cost(start.segment, 1.0 - start.t, metric))];
        if !ss.raw.one_way || start.t <= 0.0 {
            sources.push((ss.raw.from, self.cost(start.segment, start.t, metric)));
        }
        // Out of it to the end: from the segment's `from` end, and from its
        // `to` end unless one-way (or the end is at that end).
        let mut sinks = vec![(es.raw.from, self.cost(end.segment, end.t, metric))];
        if !es.raw.one_way || end.t >= 1.0 {
            sinks.push((es.raw.to, self.cost(end.segment, 1.0 - end.t, metric)));
        }
        let (gx, gy) = self.project(end.point);
        let goal = (gx as f32, gy as f32);
        let per_m = match metric {
            Metric::Distance => 1.0,
            Metric::Time => 1.0 / self.top_mps,
        };
        let h = |i: u32| {
            if i == target {
                0.0
            } else {
                dist(self.xy[i as usize], goal) * per_m
            }
        };
        let mut g = vec![f32::INFINITY; n + 1];
        // How each node was reached: the node before it and the segment.
        let mut prev = vec![(u32::MAX, u32::MAX); n + 1];
        let mut heap = BinaryHeap::new();
        if let Some(c) = direct {
            // Reached straight from the start: no node before it.
            g[n] = c;
            heap.push(Item {
                f: c,
                g: c,
                node: target,
            });
        }
        for &(node, c) in &sources {
            if c < g[node as usize] {
                g[node as usize] = c;
                heap.push(Item {
                    f: c + h(node),
                    g: c,
                    node,
                });
            }
        }
        while let Some(Item { g: gn, node, .. }) = heap.pop() {
            if gn > g[node as usize] {
                continue; // a stale entry
            }
            if node == target {
                break;
            }
            let mut relax = |m: u32, cand: f32, how: (u32, u32), heap: &mut BinaryHeap<Item>| {
                if cand < g[m as usize] {
                    g[m as usize] = cand;
                    prev[m as usize] = how;
                    heap.push(Item {
                        f: cand + h(m),
                        g: cand,
                        node: m,
                    });
                }
            };
            for &(sink, c) in &sinks {
                if sink == node {
                    relax(target, gn + c, (node, end.segment), &mut heap);
                }
            }
            let (lo, hi) = (
                self.off[node as usize] as usize,
                self.off[node as usize + 1] as usize,
            );
            for e in lo..hi {
                let seg = self.arc_seg[e];
                if closed.contains(&seg) {
                    continue;
                }
                relax(
                    self.arc_to[e],
                    gn + self.cost(seg, 1.0, metric),
                    (node, seg),
                    &mut heap,
                );
            }
        }
        if !g[n].is_finite() {
            return None;
        }
        Some(self.pieces(&prev, start, end))
    }

    /// The pieces of the route the search found, from how it reached each
    /// node: the last piece, the whole segments, the first, in order.
    fn pieces(
        &self,
        prev: &[(u32, u32)],
        start: &Snap<'_>,
        end: &Snap<'_>,
    ) -> Vec<(LatLng, LatLng, u32)> {
        let (mut at, seg) = prev[self.pos.len()];
        if at == u32::MAX {
            return vec![(start.point, end.point, start.segment)];
        }
        let mut pieces = vec![(self.pos[at as usize], end.point, seg)];
        loop {
            let (before, seg) = prev[at as usize];
            if before == u32::MAX {
                break;
            }
            pieces.push((self.pos[before as usize], self.pos[at as usize], seg));
            at = before;
        }
        pieces.push((start.point, self.pos[at as usize], start.segment));
        pieces.reverse();
        pieces
    }
}

impl std::fmt::Debug for RoadGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoadGraph")
            .field("nodes", &self.pos.len())
            .field("segments", &self.segs.len())
            .field("names", &self.names.len())
            .field("format_version", &self.version)
            .finish_non_exhaustive()
    }
}
