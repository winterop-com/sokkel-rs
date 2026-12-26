//! Street graphs from OpenStreetMap: the Overpass query for the streets of
//! an area, its answer, and the graph. One or more answers make the graph,
//! with the name, one-way rule and speed of each street.
//!
//! Map data (c) OpenStreetMap contributors, under the Open Database
//! License. An application that shows routes or streets from it must
//! credit them.

use std::collections::HashMap;

use serde::Deserialize;

use crate::graph::{RawSegment, RoadGraph};
use crate::position::{BoundingBox, LatLng, ll};

/// How fast a vehicle goes on each class of road (OpenStreetMap's
/// `highway` tag), in km/h. A class that is not listed is not a road for
/// it. The query and the graph leave its ways out.
///
/// The speeds are those of real traffic, not the limits. The speeds of
/// [`Speeds::car`] are those of OSRM's car profile. If a way's own
/// `maxspeed` is lower, it is used instead.
///
/// ```
/// use sokkel_roads::osm::Speeds;
///
/// let car = Speeds::car();
/// assert_eq!(car.get("motorway"), Some(90));
/// assert_eq!(car.get("footway"), None); // not a road for a car
///
/// // Slower streets, and tracks too.
/// let careful = Speeds::car().with("residential", 20).with("track", 10);
/// assert_eq!(careful.get("residential"), Some(20));
/// assert!(careful.classes().any(|c| c == "track"));
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Speeds {
    classes: Vec<(String, u8)>,
}

impl Speeds {
    /// The roads that a car may use, from motorways down to service roads,
    /// at the speeds of OSRM's car profile.
    ///
    /// | Class | km/h | Class | km/h |
    /// |---|---|---|---|
    /// | `motorway` | 90 | `motorway_link` | 45 |
    /// | `trunk` | 85 | `trunk_link` | 40 |
    /// | `primary` | 65 | `primary_link` | 30 |
    /// | `secondary` | 55 | `secondary_link` | 25 |
    /// | `tertiary` | 40 | `tertiary_link` | 20 |
    /// | `unclassified` | 25 | `residential` | 25 |
    /// | `living_street` | 10 | `service` | 15 |
    /// | `road` (not yet classified) | 25 | | |
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// assert_eq!(Speeds::car().classes().count(), 15);
    /// assert_eq!(Speeds::car(), Speeds::default());
    /// ```
    pub fn car() -> Speeds {
        let table: [(&str, u8); 15] = [
            ("motorway", 90),
            ("motorway_link", 45),
            ("trunk", 85),
            ("trunk_link", 40),
            ("primary", 65),
            ("primary_link", 30),
            ("secondary", 55),
            ("secondary_link", 25),
            ("tertiary", 40),
            ("tertiary_link", 20),
            ("unclassified", 25),
            ("residential", 25),
            ("living_street", 10),
            ("service", 15),
            ("road", 25),
        ];
        Speeds {
            classes: table.iter().map(|&(c, v)| (c.to_owned(), v)).collect(),
        }
    }

    /// No classes at all. List your own with [`Speeds::with`].
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// let trucks = Speeds::none().with("motorway", 80).with("trunk", 70);
    /// assert_eq!(trucks.classes().collect::<Vec<_>>(), ["motorway", "trunk"]);
    /// ```
    pub fn none() -> Speeds {
        Speeds {
            classes: Vec::new(),
        }
    }

    /// These speeds with `class` at `kmh` (at least 1), added or changed.
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// assert_eq!(Speeds::car().with("service", 5).get("service"), Some(5));
    /// assert_eq!(Speeds::none().with("track", 0).get("track"), Some(1));
    /// ```
    pub fn with(mut self, class: &str, kmh: u8) -> Speeds {
        let kmh = kmh.max(1);
        match self.classes.iter_mut().find(|(c, _)| c == class) {
            Some(entry) => entry.1 = kmh,
            None => self.classes.push((class.to_owned(), kmh)),
        }
        self
    }

    /// These speeds without `class`, which is then not a road.
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// let no_service = Speeds::car().without("service");
    /// assert_eq!(no_service.get("service"), None);
    /// ```
    pub fn without(mut self, class: &str) -> Speeds {
        self.classes.retain(|(c, _)| c != class);
        self
    }

    /// The speed on `class`, in km/h, or none when it is not a road.
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// assert_eq!(Speeds::car().get("residential"), Some(25));
    /// assert_eq!(Speeds::car().get("cycleway"), None);
    /// ```
    pub fn get(&self, class: &str) -> Option<u8> {
        self.classes
            .iter()
            .find(|(c, _)| c == class)
            .map(|&(_, v)| v)
    }

    /// The classes listed, in the order they were added.
    ///
    /// ```
    /// use sokkel_roads::osm::Speeds;
    ///
    /// assert_eq!(Speeds::car().classes().next(), Some("motorway"));
    /// ```
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.classes.iter().map(|(c, _)| c.as_str())
    }
}

impl Default for Speeds {
    fn default() -> Speeds {
        Speeds::car()
    }
}

/// The Overpass query for the roads in `area` of the classes that `speeds`
/// lists. It asks for the ways with their tags (names, one-way rules,
/// limits), then their nodes. It leaves out what [`GraphBuilder`] leaves
/// out: private roads and roads closed to motor vehicles, parking aisles,
/// drive-throughs, and areas.
///
/// Post it to an Overpass server's `/api/interpreter` as the form field
/// `data`. Or use [`fetch`](crate::fetch) (the `fetch` feature), which
/// does that with tiles and retries.
///
/// ```
/// use sokkel_roads::BoundingBox;
/// use sokkel_roads::osm::{Speeds, query};
///
/// let q = query(BoundingBox::new(48.85, 2.28, 48.87, 2.31), &Speeds::car());
/// assert!(q.starts_with("[out:json]"));
/// assert!(q.contains("(48.85,2.28,48.87,2.31)"));
/// assert!(q.contains("motorway|motorway_link"));
/// ```
pub fn query(area: BoundingBox, speeds: &Speeds) -> String {
    let BoundingBox {
        south: s,
        west: w,
        north: n,
        east: e,
    } = area;
    let classes = speeds.classes().collect::<Vec<_>>().join("|");
    format!(
        r#"[out:json][timeout:180];
way["highway"~"^({classes})$"]["access"!~"^(private|no)$"]["motor_vehicle"!~"^(private|no)$"]["service"!~"^(parking_aisle|drive-through)$"]["area"!="yes"]({s},{w},{n},{e});
out body qt;
>;
out skel qt;"#
    )
}

/// One element of an Overpass answer.
///
/// ```
/// use sokkel_roads::osm::Element;
///
/// let node: Element = serde_json::from_str(r#"{"type": "node", "id": 1, "lat": 1.5, "lon": 2.5}"#)?;
/// assert!(matches!(node, Element::Node { id: 1, .. }));
/// let other: Element = serde_json::from_str(r#"{"type": "relation", "id": 7}"#)?;
/// assert!(matches!(other, Element::Other));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Element {
    /// A point: where a street meets another or bends.
    Node {
        /// OpenStreetMap's id of the node.
        id: i64,
        /// Its latitude.
        lat: f64,
        /// Its longitude.
        lon: f64,
    },
    /// A street, or a stretch of one, as the nodes along it.
    Way {
        /// OpenStreetMap's id of the way.
        id: i64,
        /// The ids of its nodes, in order.
        nodes: Vec<i64>,
        /// Its tags: `highway`, `name`, `oneway`, `junction`, `maxspeed`,
        /// `access` and others.
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    /// Any other element (a relation). A street graph does not use it.
    #[serde(other)]
    Other,
}

/// An Overpass answer in JSON (`[out:json]`).
///
/// ```
/// use sokkel_roads::osm::Response;
///
/// let answer = Response::from_json(br#"{"elements": [{"type": "node", "id": 1, "lat": 1.0, "lon": 2.0}]}"#)?;
/// assert_eq!(answer.elements.len(), 1);
/// assert!(answer.failure().is_none());
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Response {
    /// Its nodes and ways.
    #[serde(default)]
    pub elements: Vec<Element>,
    /// What the server remarked, if anything. If a query ran out of time
    /// or memory, this says so, beside the part that it got.
    #[serde(default)]
    pub remark: Option<String>,
}

impl Response {
    /// An answer read from Overpass's JSON.
    ///
    /// # Errors
    ///
    /// serde_json's error when the bytes are not an Overpass answer, such
    /// as the HTML page of a busy server.
    ///
    /// ```
    /// use sokkel_roads::osm::Response;
    ///
    /// assert!(Response::from_json(b"{\"elements\": []}").is_ok());
    /// assert!(Response::from_json(b"<html>busy</html>").is_err());
    /// ```
    pub fn from_json(json: &[u8]) -> Result<Response, serde_json::Error> {
        serde_json::from_slice(json)
    }

    /// The error that the server reported in its remark, when the answer
    /// is incomplete. The query timed out or ran out of memory part way.
    ///
    /// ```
    /// use sokkel_roads::osm::Response;
    ///
    /// let cut = Response::from_json(
    ///     br#"{"elements": [], "remark": "runtime error: Query timed out in \"query\" at line 2 after 181 seconds."}"#,
    /// )?;
    /// assert!(cut.failure().is_some_and(|why| why.contains("timed out")));
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    pub fn failure(&self) -> Option<&str> {
        self.remark
            .as_deref()
            .filter(|r| r.contains("error"))
            .map(str::trim)
    }
}

/// Which ways a vehicle may take along a street.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Both,
    /// Along the order of the way's nodes only.
    Forward,
    /// Against it only.
    Backward,
}

/// The way's one-way rule: `oneway=yes`, `true` or `1` one way, `-1` or
/// `reverse` the other, `no` both; untagged motorways and roundabouts are
/// one-way by OpenStreetMap's convention. `reversible` and `alternating`
/// (one way at a time) count as both.
fn direction(tags: &HashMap<String, String>) -> Direction {
    match tags.get("oneway").map(String::as_str) {
        Some("yes" | "true" | "1") => Direction::Forward,
        Some("-1" | "reverse") => Direction::Backward,
        Some("no" | "false" | "0" | "reversible" | "alternating") => Direction::Both,
        _ => {
            let motorway = tags.get("highway").is_some_and(|h| h == "motorway");
            let roundabout = tags
                .get("junction")
                .is_some_and(|j| j == "roundabout" || j == "circular");
            if motorway || roundabout {
                Direction::Forward
            } else {
                Direction::Both
            }
        }
    }
}

/// A `maxspeed` in km/h: a number, or a number of `mph`. Words (`none`,
/// `walk`, `RU:urban`) give none.
fn max_speed(tag: &str) -> Option<f64> {
    let first = tag.split(';').next()?.trim();
    let (number, factor) = match first.strip_suffix("mph") {
        Some(n) => (n.trim(), 1.609_344),
        None => (first.strip_suffix("km/h").unwrap_or(first).trim(), 1.0),
    };
    let v: f64 = number.parse().ok()?;
    (v.is_finite() && v > 0.0).then_some(v * factor)
}

/// Whether a way is a road the graph keeps, by the same rules as
/// [`query`]; its speed if it is.
fn road_speed(tags: &HashMap<String, String>, speeds: &Speeds) -> Option<u8> {
    let tag = |k: &str| tags.get(k).map(String::as_str);
    let class_speed = speeds.get(tag("highway")?)?;
    let closed = |v: Option<&str>| matches!(v, Some("private" | "no"));
    if closed(tag("access"))
        || closed(tag("motor_vehicle"))
        || matches!(tag("service"), Some("parking_aisle" | "drive-through"))
        || tag("area") == Some("yes")
    {
        return None;
    }
    let limit = tag("maxspeed").and_then(max_speed);
    let kmh = limit.map_or(f64::from(class_speed), |l| l.min(f64::from(class_speed)));
    Some(kmh.round().clamp(1.0, 255.0) as u8)
}

/// What is known of the street between two nodes, `lo` and `hi` by id.
#[derive(Clone, Copy)]
struct Link {
    /// Whether a vehicle may go from `lo` to `hi`.
    up: bool,
    /// Whether a vehicle may go from `hi` to `lo`.
    down: bool,
    name: Option<u32>,
    kmh: u8,
}

/// Builds a street graph from the elements of one or more Overpass
/// answers. These are the tiles of an area, joined where they meet.
///
/// Ways are kept by the rules of [`query`]. Their `highway` class must be
/// listed in its [`Speeds`], and they must not be private or a parking
/// aisle. Thus an extract from a file, or one written by hand, builds the
/// same graph as Overpass's answer. Each part of a way between two of its
/// nodes gets the way's name, one-way rule and speed.
///
/// [`GraphBuilder::build`] keeps the largest part of the streets in which
/// you can drive from every point to every other.
///
/// ```
/// use sokkel_roads::osm::{GraphBuilder, Response};
///
/// let answer = Response::from_json(br#"{"elements": [
///     {"type": "node", "id": 1, "lat": 50.0, "lon": 8.0},
///     {"type": "node", "id": 2, "lat": 50.001, "lon": 8.0},
///     {"type": "node", "id": 3, "lat": 50.001, "lon": 8.001},
///     {"type": "way", "id": 10, "nodes": [1, 2, 3],
///      "tags": {"highway": "residential", "name": "Elm Street"}},
///     {"type": "way", "id": 11, "nodes": [3, 1],
///      "tags": {"highway": "footway"}}
/// ]}"#)?;
/// let mut builder = GraphBuilder::default();
/// builder.add(answer.elements);
/// let graph = builder.build();
/// assert_eq!((graph.node_count(), graph.segment_count()), (3, 2)); // no footway
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Default)]
pub struct GraphBuilder {
    speeds: Speeds,
    coords: HashMap<i64, LatLng>,
    links: HashMap<(i64, i64), Link>,
    names: Vec<String>,
    name_ix: HashMap<String, u32>,
}

impl GraphBuilder {
    /// A builder that keeps the road classes of `speeds`, at their speeds.
    /// [`GraphBuilder::default`] is for cars ([`Speeds::car`]).
    ///
    /// ```
    /// use sokkel_roads::osm::{GraphBuilder, Speeds};
    ///
    /// let builder = GraphBuilder::new(Speeds::car().without("service"));
    /// assert_eq!(builder.build().node_count(), 0); // nothing added yet
    /// ```
    pub fn new(speeds: Speeds) -> GraphBuilder {
        GraphBuilder {
            speeds,
            ..GraphBuilder::default()
        }
    }

    /// Add the elements of one answer: its nodes, and the roads between
    /// them. A node or a street that several tiles share is kept once.
    ///
    /// ```
    /// use sokkel_roads::osm::{Element, GraphBuilder};
    ///
    /// let mut builder = GraphBuilder::default();
    /// // The two halves of a street, as two tiles might give them.
    /// builder.add([
    ///     Element::Node { id: 1, lat: 50.0, lon: 8.0 },
    ///     Element::Node { id: 2, lat: 50.001, lon: 8.0 },
    ///     Element::Way { id: 9, nodes: vec![1, 2], tags: [("highway".into(), "primary".into())].into() },
    /// ]);
    /// builder.add([
    ///     Element::Node { id: 2, lat: 50.001, lon: 8.0 },
    ///     Element::Node { id: 3, lat: 50.002, lon: 8.0 },
    ///     Element::Way { id: 9, nodes: vec![1, 2, 3], tags: [("highway".into(), "primary".into())].into() },
    /// ]);
    /// let graph = builder.build();
    /// assert_eq!((graph.node_count(), graph.segment_count()), (3, 2));
    /// ```
    pub fn add(&mut self, elements: impl IntoIterator<Item = Element>) {
        let mut ways = Vec::new();
        for el in elements {
            match el {
                Element::Node { id, lat, lon } => {
                    // Kept to the millionth of a degree (about 11 cm), as
                    // the file keeps them.
                    let round = |v: f64| (v * 1e6).round() / 1e6;
                    self.coords.insert(id, ll(round(lat), round(lon)));
                }
                Element::Way { nodes, tags, .. } => {
                    let Some(kmh) = road_speed(&tags, &self.speeds) else {
                        continue;
                    };
                    let name = tags.get("name").map(|n| n.trim()).filter(|n| !n.is_empty());
                    let name = name.map(|n| self.name_index(n));
                    ways.push((nodes, direction(&tags), name, kmh));
                }
                Element::Other => {}
            }
        }
        for (nodes, dir, name, kmh) in ways {
            for pair in nodes.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a == b {
                    continue;
                }
                let along = dir != Direction::Backward;
                let against = dir != Direction::Forward;
                let (up, down) = if a < b {
                    (along, against)
                } else {
                    (against, along)
                };
                let link = self.links.entry((a.min(b), a.max(b))).or_insert(Link {
                    up: false,
                    down: false,
                    name: None,
                    kmh,
                });
                link.up |= up;
                link.down |= down;
                link.kmh = link.kmh.max(kmh);
                if link.name.is_none() {
                    link.name = name;
                }
            }
        }
    }

    fn name_index(&mut self, name: &str) -> u32 {
        if let Some(&i) = self.name_ix.get(name) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.push(name.to_owned());
        self.name_ix.insert(name.to_owned(), i);
        i
    }

    /// The graph of the largest part of the roads in which you can drive
    /// from every point to every other (a strongly connected component).
    /// Thus a route exists between any two points of it. Islands, and the
    /// far end of a one-way street with no way back, are left out.
    ///
    /// ```
    /// use sokkel_roads::osm::{GraphBuilder, Response};
    ///
    /// // A two-way street, and a one-way spur off it with no way back.
    /// let answer = Response::from_json(br#"{"elements": [
    ///     {"type": "node", "id": 1, "lat": 50.0, "lon": 8.0},
    ///     {"type": "node", "id": 2, "lat": 50.001, "lon": 8.0},
    ///     {"type": "node", "id": 3, "lat": 50.002, "lon": 8.0},
    ///     {"type": "way", "id": 10, "nodes": [1, 2], "tags": {"highway": "residential"}},
    ///     {"type": "way", "id": 11, "nodes": [2, 3], "tags": {"highway": "residential", "oneway": "yes"}}
    /// ]}"#)?;
    /// let mut builder = GraphBuilder::default();
    /// builder.add(answer.elements);
    /// assert_eq!(builder.build().node_count(), 2);
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    pub fn build(self) -> RoadGraph {
        let links: Vec<((i64, i64), Link)> = self
            .links
            .into_iter()
            .filter(|((a, b), _)| self.coords.contains_key(a) && self.coords.contains_key(b))
            .collect();
        let mut ids: Vec<i64> = links.iter().flat_map(|((a, b), _)| [*a, *b]).collect();
        ids.sort_unstable();
        ids.dedup();
        let index = |id: i64| ids.binary_search(&id).map_or(u32::MAX, |i| i as u32);
        let arcs: Vec<(u32, u32)> = links
            .iter()
            .flat_map(|&((a, b), l)| {
                let (a, b) = (index(a), index(b));
                [l.up.then_some((a, b)), l.down.then_some((b, a))]
            })
            .flatten()
            .collect();
        let part = largest_strong_part(ids.len(), &arcs);
        // The kept nodes, by OpenStreetMap id, numbered anew.
        let mut renumber = vec![u32::MAX; ids.len()];
        let mut pos = Vec::new();
        for (i, &id) in ids.iter().enumerate() {
            if part[i] {
                renumber[i] = pos.len() as u32;
                pos.push(self.coords[&id]);
            }
        }
        let mut segments: Vec<RawSegment> = links
            .iter()
            .filter_map(|&((a, b), l)| {
                let (a, b) = (renumber[index(a) as usize], renumber[index(b) as usize]);
                if a == u32::MAX || b == u32::MAX {
                    return None;
                }
                let (from, to) = if l.up { (a, b) } else { (b, a) };
                Some(RawSegment {
                    from,
                    to,
                    name: l.name.unwrap_or(crate::graph::NO_NAME),
                    kmh: l.kmh,
                    one_way: l.up != l.down,
                })
            })
            .collect();
        segments.sort_unstable_by_key(|s| (s.from.min(s.to), s.from.max(s.to)));
        // Only the names still in use, in order of first use.
        let mut names = Vec::new();
        let mut renamed: HashMap<u32, u32> = HashMap::new();
        for s in &mut segments {
            if s.name != crate::graph::NO_NAME {
                s.name = *renamed.entry(s.name).or_insert_with(|| {
                    names.push(self.names[s.name as usize].clone());
                    (names.len() - 1) as u32
                });
            }
        }
        RoadGraph::from_parts(pos, segments, names, crate::format::FORMAT_VERSION, true)
    }
}

/// Which of `n` nodes are in the largest strongly connected part of the
/// arcs, by Kosaraju's two passes (without recursion, for big cities).
/// Ties go to the part with the lowest node.
fn largest_strong_part(n: usize, arcs: &[(u32, u32)]) -> Vec<bool> {
    let csr = |flip: bool| {
        let mut off = vec![0usize; n + 1];
        for &(a, b) in arcs {
            off[if flip { b } else { a } as usize + 1] += 1;
        }
        for i in 0..n {
            off[i + 1] += off[i];
        }
        let mut fill = off.clone();
        let mut to = vec![0u32; arcs.len()];
        for &(a, b) in arcs {
            let (a, b) = if flip { (b, a) } else { (a, b) };
            to[fill[a as usize]] = b;
            fill[a as usize] += 1;
        }
        (off, to)
    };
    let (off, to) = csr(false);
    // First pass: the order in which nodes finish.
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for start in 0..n {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![(start, off[start])];
        while let Some(top) = stack.last_mut() {
            let (v, next) = *top;
            if next < off[v + 1] {
                top.1 += 1;
                let w = to[next] as usize;
                if !seen[w] {
                    seen[w] = true;
                    stack.push((w, off[w]));
                }
            } else {
                order.push(v);
                stack.pop();
            }
        }
    }
    // Second pass, on the arcs reversed, in reverse finishing order: each
    // search finds one part.
    let (roff, rto) = csr(true);
    let mut part = vec![u32::MAX; n];
    let mut best: (usize, usize, u32) = (0, usize::MAX, 0); // size, lowest node, part
    for (k, &start) in order.iter().rev().enumerate() {
        if part[start] != u32::MAX {
            continue;
        }
        let id = k as u32;
        part[start] = id;
        let (mut size, mut lowest) = (0, start);
        let mut stack = vec![start];
        while let Some(v) = stack.pop() {
            size += 1;
            lowest = lowest.min(v);
            for &w in &rto[roff[v]..roff[v + 1]] {
                if part[w as usize] == u32::MAX {
                    part[w as usize] = id;
                    stack.push(w as usize);
                }
            }
        }
        if size > best.0 || (size == best.0 && lowest < best.1) {
            best = (size, lowest, id);
        }
    }
    part.iter().map(|&p| best.0 > 0 && p == best.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    #[test]
    fn one_way_rules_follow_the_tags_and_conventions() {
        let d = |p: &[(&str, &str)]| direction(&tags(p));
        assert!(d(&[("highway", "residential")]) == Direction::Both);
        assert!(d(&[("oneway", "yes")]) == Direction::Forward);
        assert!(d(&[("oneway", "-1")]) == Direction::Backward);
        assert!(d(&[("highway", "motorway")]) == Direction::Forward);
        assert!(d(&[("highway", "motorway"), ("oneway", "no")]) == Direction::Both);
        assert!(d(&[("junction", "roundabout")]) == Direction::Forward);
        assert!(d(&[("oneway", "reversible")]) == Direction::Both);
    }

    #[test]
    fn speeds_take_the_lower_of_class_and_limit() {
        let car = Speeds::car();
        let s = |p: &[(&str, &str)]| road_speed(&tags(p), &car);
        assert_eq!(s(&[("highway", "primary")]), Some(65));
        assert_eq!(s(&[("highway", "primary"), ("maxspeed", "30")]), Some(30));
        assert_eq!(
            s(&[("highway", "primary"), ("maxspeed", "20 mph")]),
            Some(32)
        );
        assert_eq!(s(&[("highway", "primary"), ("maxspeed", "100")]), Some(65));
        assert_eq!(s(&[("highway", "primary"), ("maxspeed", "none")]), Some(65));
        assert_eq!(s(&[("highway", "footway")]), None);
        assert_eq!(
            s(&[("highway", "service"), ("service", "parking_aisle")]),
            None
        );
        assert_eq!(
            s(&[("highway", "residential"), ("access", "private")]),
            None
        );
        assert_eq!(s(&[("name", "No Class")]), None);
    }

    #[test]
    fn the_largest_strong_part_leaves_out_one_way_dead_ends() {
        // 0 <-> 1 <-> 2, 2 -> 3 (no way back), 4 <-> 5.
        let arcs = [(0, 1), (1, 0), (1, 2), (2, 1), (2, 3), (4, 5), (5, 4)];
        let part = largest_strong_part(6, &arcs);
        assert_eq!(part, [true, true, true, false, false, false]);
        assert_eq!(largest_strong_part(0, &[]), Vec::<bool>::new());
    }
}
