//! The graph built from the fixture and from small extracts: what is kept,
//! one-way streets, routes, snapping, names, and the file.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sokkel_roads::osm::{GraphBuilder, Response, Speeds};
use sokkel_roads::{LatLng, Metric, RoadGraph, ll};

fn build(json: &[u8]) -> RoadGraph {
    let mut b = GraphBuilder::default();
    b.add(Response::from_json(json).unwrap().elements);
    b.build()
}

fn town() -> RoadGraph {
    build(include_bytes!("../fixtures/town.json"))
}

#[test]
fn the_town_keeps_its_connected_roads_and_nothing_else() {
    let t = town();
    // 20 corners, 2 on the ring road, the end of a service road. Not the
    // island, the one-way quarry road with no way back, the footway or the
    // private drive.
    assert_eq!(t.node_count(), 23);
    assert_eq!(t.segment_count(), 35);
    let named = |n: &str| t.segments().filter(|s| s.street == Some(n)).count();
    assert_eq!(named("Island Road"), 0);
    assert_eq!(named("Quarry Road"), 0);
    assert_eq!(named("Park Path"), 0);
    assert_eq!(named("Private Drive"), 0);
    assert_eq!(named("Ring Road"), 3);
    assert_eq!(t.segments().filter(|s| s.street.is_none()).count(), 1);
    // Speeds: the class's, or the lower limit.
    let speed = |n: &str| {
        t.segments()
            .find(|s| s.street == Some(n))
            .unwrap()
            .speed_kmh
    };
    assert_eq!(speed("Ring Road"), 80);
    assert_eq!(speed("High Street"), 50);
    assert_eq!(speed("Market Street"), 30);
    assert_eq!(speed("Church Lane"), 10);
}

#[test]
fn one_way_streets_are_driven_only_their_way() {
    let t = town();
    // Baker Lane is southbound: its segments run from north to south.
    for s in t.segments().filter(|s| s.street == Some("Baker Lane")) {
        assert!(s.one_way && s.from.lat > s.to.lat);
    }
    // Down Baker Lane directly; up it, around.
    let (north, south) = (ll(45.0025, 7.0045), ll(45.0005, 7.0045));
    let down = t.route(north, south, Metric::Distance).unwrap();
    let up = t.route(south, north, Metric::Distance).unwrap();
    assert!((down.distance_m - 222.0).abs() < 2.0, "{}", down.distance_m);
    assert!(up.distance_m > down.distance_m + 200.0, "{}", up.distance_m);
    // On one segment, against its way: around the block.
    let (a, b) = (ll(45.0010, 7.0040), ll(45.0010, 7.0035));
    let back = t.route(a, b, Metric::Distance).unwrap();
    assert!(back.distance_m > 300.0, "{}", back.distance_m);
    let ahead = t.route(b, a, Metric::Distance).unwrap();
    assert!(
        (ahead.distance_m - 39.4).abs() < 1.0,
        "{}",
        ahead.distance_m
    );
    assert_eq!(ahead.path.points().len(), 4); // start, street, street, end
}

#[test]
fn routes_never_beat_the_straight_line_and_time_matches_speed() {
    let t = town();
    let points: Vec<LatLng> = (0..6)
        .flat_map(|i| {
            (0..6).map(move |j| {
                ll(
                    44.9995 + f64::from(i) * 0.0008,
                    6.9995 + f64::from(j) * 0.0014,
                )
            })
        })
        .collect();
    for &a in &points {
        for &b in &points {
            let short = t.route(a, b, Metric::Distance).unwrap();
            let fast = t.route(a, b, Metric::Time).unwrap();
            let (sa, sb) = (t.snap(a).unwrap().point, t.snap(b).unwrap().point);
            assert!(short.distance_m + 0.5 >= sa.distance_m(sb));
            assert!(short.distance_m <= fast.distance_m + 0.5);
            assert!(fast.duration_s <= short.duration_s + 0.05);
            assert_eq!(short.path.first(), a);
            assert_eq!(short.path.last(), b);
            // At most 80 km/h, at least 10.
            let mps = short.distance_m / short.duration_s.max(1e-9);
            assert!(
                short.distance_m < 0.01 || (2.7..=22.3).contains(&mps),
                "{mps}"
            );
        }
    }
}

#[test]
fn the_shortest_and_the_fastest_differ_where_a_fast_road_goes_round() {
    let t = town();
    let (a, b) = (ll(45.0, 7.0), ll(45.0, 7.006));
    let short = t.route(a, b, Metric::Distance).unwrap();
    let fast = t.route(a, b, Metric::Time).unwrap();
    assert!(
        (short.distance_m - 472.0).abs() < 2.0,
        "{}",
        short.distance_m
    );
    assert!((fast.distance_m - 694.0).abs() < 3.0, "{}", fast.distance_m);
    assert!((fast.duration_s - 694.0 / (80.0 / 3.6)).abs() < 1.0);
    assert_eq!(t.path(a, b).length_m(), short.path.length_m());
}

#[test]
fn names_snaps_and_distances() {
    let t = town();
    assert_eq!(t.street_at(ll(45.0010, 7.0022)), Some("Mill Street"));
    // The unnamed service road is passed over for the named street nearby.
    assert_eq!(t.street_at(ll(45.0024, 7.0036)), Some("Market Street"));
    let snap = t.snap(ll(45.0024, 7.0036)).unwrap();
    assert!(snap.street.is_none() && snap.distance_m < 5.0);
    // Far away: still snapped; no street name.
    let far = ll(46.0, 8.0);
    assert!(t.snap(far).unwrap().distance_m > 100_000.0);
    assert_eq!(t.street_at(far), None);
}

#[test]
fn a_long_street_passing_under_a_point_is_found_beside_a_denser_one() {
    // A 2 km avenue with a side street of short segments ending on it.
    let g = build(
        br#"{"elements": [
            {"type": "node", "id": 1, "lat": -23.55, "lon": -46.66},
            {"type": "node", "id": 2, "lat": -23.55, "lon": -46.64},
            {"type": "node", "id": 3, "lat": -23.5492, "lon": -46.65},
            {"type": "node", "id": 4, "lat": -23.5488, "lon": -46.65},
            {"type": "node", "id": 5, "lat": -23.5484, "lon": -46.65},
            {"type": "node", "id": 6, "lat": -23.548, "lon": -46.65},
            {"type": "way", "id": 100, "nodes": [1, 2], "tags": {"highway": "primary", "name": "Long Avenue"}},
            {"type": "way", "id": 101, "nodes": [3, 4, 5, 6, 2], "tags": {"highway": "residential", "name": "Side Street"}},
            {"type": "way", "id": 102, "nodes": [1, 3], "tags": {"highway": "residential"}}
        ]}"#,
    );
    assert_eq!(g.street_at(ll(-23.54995, -46.65)), Some("Long Avenue"));
    assert_eq!(g.street_at(ll(-23.5486, -46.6501)), Some("Side Street"));
}

#[test]
fn tiles_that_share_a_street_join_into_one_graph() {
    let tile = |nodes: &str, ids: &str| {
        Response::from_json(
            format!(
                r#"{{"elements": [{nodes}, {{"type": "way", "id": 1, "nodes": [{ids}], "tags": {{"highway": "secondary", "name": "Long Road"}}}}]}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    };
    let n =
        |id: i64, lng: f64| format!(r#"{{"type": "node", "id": {id}, "lat": 1.0, "lon": {lng}}}"#);
    let mut b = GraphBuilder::new(Speeds::car());
    // Overpass gives a way crossing a tile's edge whole, with all its nodes.
    b.add(tile(&[n(1, 10.0), n(2, 10.01), n(3, 10.02)].join(","), "1, 2, 3").elements);
    b.add(tile(&[n(1, 10.0), n(2, 10.01), n(3, 10.02)].join(","), "1, 2, 3").elements);
    let g = b.build();
    assert_eq!((g.node_count(), g.segment_count()), (3, 2));
    let r = g
        .route(ll(1.0, 10.0), ll(1.0, 10.02), Metric::Time)
        .unwrap();
    assert!((r.distance_m - ll(1.0, 10.0).distance_m(ll(1.0, 10.02))).abs() < 1.0);
}

#[test]
fn an_empty_graph_answers_nothing_but_does_not_fail() {
    let g = GraphBuilder::default().build();
    assert_eq!(g.node_count(), 0);
    assert!(g.snap(ll(1.0, 2.0)).is_none());
    assert!(
        g.route(ll(1.0, 2.0), ll(1.1, 2.0), Metric::Distance)
            .is_none()
    );
    assert_eq!(g.path(ll(1.0, 2.0), ll(1.1, 2.0)).points().len(), 2);
    let again = RoadGraph::from_bytes(&g.to_bytes()).unwrap();
    assert_eq!(again.segment_count(), 0);
}

#[test]
fn the_file_keeps_everything_routes_use() {
    let t = town();
    let kept = RoadGraph::from_bytes(&t.to_bytes()).unwrap();
    assert_eq!(
        kept.segments().collect::<Vec<_>>(),
        t.segments().collect::<Vec<_>>()
    );
    let (a, b) = (ll(45.0028, 7.0003), ll(45.0001, 7.0059));
    for metric in [Metric::Distance, Metric::Time] {
        assert_eq!(kept.route(a, b, metric), t.route(a, b, metric));
    }
}

#[test]
fn the_fastest_route_may_leave_a_slow_street_and_come_back() {
    // A slow lane from 1 to 2, and a fast road round it through 3 and 4.
    let g = build(
        br#"{"elements": [
            {"type": "node", "id": 1, "lat": 10.0, "lon": 20.0},
            {"type": "node", "id": 2, "lat": 10.0, "lon": 20.01},
            {"type": "node", "id": 3, "lat": 10.0005, "lon": 20.0},
            {"type": "node", "id": 4, "lat": 10.0005, "lon": 20.01},
            {"type": "way", "id": 1, "nodes": [1, 2], "tags": {"highway": "living_street"}},
            {"type": "way", "id": 2, "nodes": [1, 3, 4, 2], "tags": {"highway": "motorway", "oneway": "no"}}
        ]}"#,
    );
    // Both ends on the lane, near its two ends.
    let (a, b) = (ll(10.0, 20.0002), ll(10.0, 20.0098));
    let short = g.route(a, b, Metric::Distance).unwrap();
    let fast = g.route(a, b, Metric::Time).unwrap();
    assert!(
        (short.distance_m - a.distance_m(b)).abs() < 0.5,
        "straight along the lane"
    );
    assert!(
        fast.duration_s < short.duration_s / 3.0,
        "{} {}",
        fast.duration_s,
        short.duration_s
    );
    assert!(fast.distance_m > short.distance_m);
}

#[test]
fn a_route_from_or_to_the_end_of_a_one_way_street_may_turn_there() {
    // A one-way street from 1 to 2, a two-way street from 1 to 3, and a
    // two-way street from 2 to 3: from 1 to 3 is straight, not round by 2.
    let g = build(
        br#"{"elements": [
            {"type": "node", "id": 1, "lat": 45.0, "lon": 7.0},
            {"type": "node", "id": 2, "lat": 45.0, "lon": 7.01},
            {"type": "node", "id": 3, "lat": 45.001, "lon": 7.005},
            {"type": "way", "id": 1, "nodes": [1, 2], "tags": {"highway": "residential", "oneway": "yes"}},
            {"type": "way", "id": 2, "nodes": [1, 3, 2], "tags": {"highway": "residential"}}
        ]}"#,
    );
    let (one, two, three) = (ll(45.0, 7.0), ll(45.0, 7.01), ll(45.001, 7.005));
    for (a, b) in [(one, three), (three, two), (two, three)] {
        let r = g.route(a, b, Metric::Distance).unwrap();
        assert!(
            (r.distance_m - a.distance_m(b)).abs() < 1.0,
            "{a:?} {b:?}: {}",
            r.distance_m
        );
    }
    // Into the one-way street at its end, against its way: round by 3.
    let r = g.route(two, one, Metric::Distance).unwrap();
    assert!(
        r.distance_m > two.distance_m(one) + 25.0,
        "{}",
        r.distance_m
    );
}

#[test]
fn a_street_is_found_within_any_distance() {
    let t = town();
    // 40 m south of South Street.
    let p = ll(45.0, 7.0022).offset_m(-40.0, 0.0);
    for within_m in [50.0, 1e12, f64::MAX, f64::INFINITY] {
        assert_eq!(
            t.street_near(p, within_m),
            Some("South Street"),
            "{within_m}"
        );
    }
}

#[test]
fn a_route_goes_around_the_places_it_avoids() {
    let town = town();
    let (a, b) = (ll(45.0, 7.0), ll(45.0, 7.006));
    let free = town.route(a, b, Metric::Distance).unwrap();
    let gate = free.path.at(free.distance_m / 2.0);
    let around = town
        .route_avoiding(a, b, Metric::Distance, &[gate], 10.0)
        .unwrap();
    assert!(around.distance_m > free.distance_m);
    let passes = |r: &sokkel_roads::Route| {
        (0..=(r.distance_m as u32)).any(|m| r.path.at(f64::from(m)).distance_m(gate) <= 10.0)
    };
    assert!(passes(&free));
    assert!(!passes(&around));
    // Nothing to avoid, or only a place far from each street: the usual route.
    let far = gate.offset_m(5_000.0, 0.0);
    for avoid in [&[][..], &[far], &[ll(f64::NAN, 0.0)]] {
        assert_eq!(
            town.route_avoiding(a, b, Metric::Distance, avoid, 10.0),
            Some(free.clone())
        );
    }
    // Each street of the town is closed.
    assert_eq!(town.route_avoiding(a, b, Metric::Time, &[gate], 1e7), None);
}
