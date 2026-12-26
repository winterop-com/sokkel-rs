//! Positions on the earth, lines through them, and boxes around them.

use serde::{Deserialize, Serialize};

/// The mean radius of the earth, in meters, as the haversine formula uses
/// it.
pub const EARTH_RADIUS_M: f64 = 6_371_000.0;

/// A WGS84 position in degrees.
///
/// ```
/// use sokkel_roads::{LatLng, ll};
///
/// let tower = LatLng { lat: 48.8584, lng: 2.2945 };
/// assert_eq!(tower, ll(48.8584, 2.2945));
/// assert_eq!(
///     serde_json::to_string(&tower)?,
///     r#"{"lat":48.8584,"lng":2.2945}"#
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "utoipa",
    schema(description = "A WGS84 position in degrees.")
)]
pub struct LatLng {
    /// Degrees north of the equator; negative south of it.
    pub lat: f64,
    /// Degrees east of Greenwich; negative west of it.
    pub lng: f64,
}

/// The position at `lat`, `lng`, in a short form.
///
/// ```
/// use sokkel_roads::ll;
///
/// let p = ll(51.5007, -0.1246);
/// assert_eq!((p.lat, p.lng), (51.5007, -0.1246));
/// ```
pub const fn ll(lat: f64, lng: f64) -> LatLng {
    LatLng { lat, lng }
}

impl LatLng {
    /// Whether both numbers are finite and in the range of the earth.
    ///
    /// ```
    /// use sokkel_roads::ll;
    ///
    /// assert!(ll(-33.8568, 151.2153).is_valid());
    /// assert!(!ll(91.0, 0.0).is_valid());
    /// assert!(!ll(f64::NAN, 0.0).is_valid());
    /// ```
    pub fn is_valid(self) -> bool {
        self.lat.is_finite()
            && self.lng.is_finite()
            && (-90.0..=90.0).contains(&self.lat)
            && (-180.0..=180.0).contains(&self.lng)
    }

    /// The great-circle distance to `o` in meters, by the haversine
    /// formula on a sphere ([`EARTH_RADIUS_M`]). It is within half a
    /// percent of the distance on the ellipsoid.
    ///
    /// ```
    /// use sokkel_roads::ll;
    ///
    /// // The Eiffel Tower to the Arc de Triomphe: about 2.2 km.
    /// let d = ll(48.8584, 2.2945).distance_m(ll(48.8738, 2.2950));
    /// assert!((1_700.0..1_750.0).contains(&d), "{d}");
    /// ```
    pub fn distance_m(self, o: LatLng) -> f64 {
        let (p1, p2) = (self.lat.to_radians(), o.lat.to_radians());
        let dp = p2 - p1;
        let dl = (o.lng - self.lng).to_radians();
        let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS_M * a.sqrt().asin()
    }

    /// The initial bearing towards `o`, in degrees clockwise from north
    /// (0 to 360).
    ///
    /// ```
    /// use sokkel_roads::ll;
    ///
    /// let here = ll(10.0, 20.0);
    /// assert!((here.bearing_to(ll(11.0, 20.0)) - 0.0).abs() < 1e-9); // north
    /// assert!((here.bearing_to(ll(10.0, 21.0)) - 90.0).abs() < 0.2); // east
    /// assert!((here.bearing_to(ll(9.0, 20.0)) - 180.0).abs() < 1e-9); // south
    /// ```
    pub fn bearing_to(self, o: LatLng) -> f64 {
        let (p1, p2) = (self.lat.to_radians(), o.lat.to_radians());
        let dl = (o.lng - self.lng).to_radians();
        let y = dl.sin() * p2.cos();
        let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
        (y.atan2(x).to_degrees() + 360.0) % 360.0
    }

    /// The point `t` of the way to `o`: 0 is here, 1 is `o`. The line is
    /// straight in degrees, which is accurate enough across a city.
    ///
    /// ```
    /// use sokkel_roads::ll;
    ///
    /// assert_eq!(ll(10.0, 20.0).lerp(ll(12.0, 24.0), 0.5), ll(11.0, 22.0));
    /// ```
    pub fn lerp(self, o: LatLng, t: f64) -> LatLng {
        ll(
            self.lat + (o.lat - self.lat) * t,
            self.lng + (o.lng - self.lng) * t,
        )
    }

    /// This point moved `north_m` meters north and `east_m` meters east
    /// (negative for south and west). It is accurate for the distances of
    /// a city.
    ///
    /// ```
    /// use sokkel_roads::ll;
    ///
    /// let here = ll(48.8584, 2.2945);
    /// let there = here.offset_m(300.0, -400.0);
    /// assert!((here.distance_m(there) - 500.0).abs() < 0.5);
    /// ```
    pub fn offset_m(self, north_m: f64, east_m: f64) -> LatLng {
        let dlat = north_m / EARTH_RADIUS_M;
        let dlng = east_m / (EARTH_RADIUS_M * self.lat.to_radians().cos());
        ll(self.lat + dlat.to_degrees(), self.lng + dlng.to_degrees())
    }
}

/// A line through positions, with its length so far at each. It finds the
/// point a given distance along it, such as for a vehicle that moves along
/// its route.
///
/// It is never empty: [`Path::through`] refuses an empty list of points
/// and [`Path::straight`] always has two. Thus every method can rely on a
/// first and a last point.
///
/// ```
/// use sokkel_roads::{Path, ll};
///
/// let start = ll(48.8584, 2.2945);
/// let corner = start.offset_m(300.0, 0.0);
/// let end = corner.offset_m(0.0, 400.0);
/// let path = Path::through(vec![start, corner, end]).expect("not empty");
/// assert!((path.length_m() - 700.0).abs() < 1.0);
/// // 500 m along: past the corner, 200 m east of it.
/// assert!(path.at(500.0).distance_m(corner.offset_m(0.0, 200.0)) < 1.0);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pts: Vec<LatLng>,
    cum: Vec<f64>,
}

impl Path {
    /// A path through `pts`, in order. None when there are no points.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// assert!(Path::through(Vec::new()).is_none());
    /// let one = Path::through(vec![ll(1.0, 2.0)]).expect("one point is a path");
    /// assert_eq!(one.length_m(), 0.0);
    /// ```
    pub fn through(pts: Vec<LatLng>) -> Option<Path> {
        if pts.is_empty() {
            return None;
        }
        let mut cum = Vec::with_capacity(pts.len());
        let mut d = 0.0;
        cum.push(0.0);
        for w in pts.windows(2) {
            d += w[0].distance_m(w[1]);
            cum.push(d);
        }
        Some(Path { pts, cum })
    }

    /// The straight line from `a` to `b`.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// let (a, b) = (ll(51.5007, -0.1246), ll(51.5033, -0.1196));
    /// assert_eq!(Path::straight(a, b).length_m(), a.distance_m(b));
    /// ```
    pub fn straight(a: LatLng, b: LatLng) -> Path {
        let d = a.distance_m(b);
        Path {
            pts: vec![a, b],
            cum: vec![0.0, d],
        }
    }

    /// Its length in meters.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// let a = ll(0.0, 0.0);
    /// let path = Path::through(vec![a, a.offset_m(100.0, 0.0), a]).expect("points");
    /// assert!((path.length_m() - 200.0).abs() < 0.01);
    /// ```
    pub fn length_m(&self) -> f64 {
        self.cum[self.cum.len() - 1]
    }

    /// Its points, the first and the last included. It is never empty.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// let (a, b) = (ll(1.0, 2.0), ll(1.001, 2.0));
    /// assert_eq!(Path::straight(a, b).points(), &[a, b]);
    /// ```
    pub fn points(&self) -> &[LatLng] {
        &self.pts
    }

    /// Where it starts.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// assert_eq!(Path::straight(ll(1.0, 2.0), ll(3.0, 4.0)).first(), ll(1.0, 2.0));
    /// ```
    pub fn first(&self) -> LatLng {
        self.pts[0]
    }

    /// Where it ends.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// assert_eq!(Path::straight(ll(1.0, 2.0), ll(3.0, 4.0)).last(), ll(3.0, 4.0));
    /// ```
    pub fn last(&self) -> LatLng {
        self.pts[self.pts.len() - 1]
    }

    /// The point `d` meters along the path, clamped to its ends.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// let (a, b) = (ll(0.0, 0.0), ll(0.0, 0.0).offset_m(1_000.0, 0.0));
    /// let path = Path::straight(a, b);
    /// assert!(path.at(250.0).distance_m(a.offset_m(250.0, 0.0)) < 0.01);
    /// assert_eq!(path.at(-5.0), a);
    /// assert_eq!(path.at(5_000.0), b);
    /// ```
    pub fn at(&self, d: f64) -> LatLng {
        if d <= 0.0 {
            return self.first();
        }
        if d >= self.length_m() {
            return self.last();
        }
        let i = self.cum.partition_point(|&c| c <= d) - 1;
        let seg = self.cum[i + 1] - self.cum[i];
        let t = if seg > 0.0 {
            (d - self.cum[i]) / seg
        } else {
            0.0
        };
        self.pts[i].lerp(self.pts[i + 1], t)
    }

    /// The rest of the path after `d` meters: what is left to drive. It
    /// starts at the point there.
    ///
    /// ```
    /// use sokkel_roads::{Path, ll};
    ///
    /// let a = ll(0.0, 0.0);
    /// let (b, c) = (a.offset_m(100.0, 0.0), a.offset_m(100.0, 100.0));
    /// let path = Path::through(vec![a, b, c]).expect("points");
    /// let rest = path.remaining(150.0);
    /// assert_eq!(rest.len(), 2);
    /// assert!(rest[0].distance_m(b.offset_m(0.0, 50.0)) < 0.01);
    /// assert_eq!(rest[1], c);
    /// ```
    pub fn remaining(&self, d: f64) -> Vec<LatLng> {
        let start = self.at(d);
        let i = self.cum.partition_point(|&c| c <= d);
        let mut out = vec![start];
        out.extend_from_slice(&self.pts[i.min(self.pts.len())..]);
        out
    }
}

/// A box between two latitudes and two longitudes, in degrees: the area to
/// fetch streets for. It does not cross the antimeridian.
///
/// ```
/// use sokkel_roads::{BoundingBox, ll};
///
/// let area = BoundingBox::new(48.85, 2.28, 48.87, 2.31);
/// assert!(area.contains(ll(48.8584, 2.2945)));
/// assert!(!area.contains(ll(51.5007, -0.1246)));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    /// The southern edge's latitude.
    pub south: f64,
    /// The western edge's longitude.
    pub west: f64,
    /// The northern edge's latitude.
    pub north: f64,
    /// The eastern edge's longitude.
    pub east: f64,
}

impl BoundingBox {
    /// The box from `south` to `north` and `west` to `east`, in the order
    /// Overpass writes a box.
    ///
    /// ```
    /// use sokkel_roads::BoundingBox;
    ///
    /// let b = BoundingBox::new(1.0, 2.0, 3.0, 4.0);
    /// assert_eq!((b.south, b.west, b.north, b.east), (1.0, 2.0, 3.0, 4.0));
    /// ```
    pub const fn new(south: f64, west: f64, north: f64, east: f64) -> BoundingBox {
        BoundingBox {
            south,
            west,
            north,
            east,
        }
    }

    /// The box around `center`, which reaches `radius_m` meters north,
    /// south, east and west of it.
    ///
    /// ```
    /// use sokkel_roads::{BoundingBox, ll};
    ///
    /// let center = ll(48.8584, 2.2945);
    /// let b = BoundingBox::around(center, 1_000.0);
    /// assert!((ll(b.north, center.lng).distance_m(center) - 1_000.0).abs() < 0.5);
    /// assert!((ll(center.lat, b.west).distance_m(center) - 1_000.0).abs() < 0.5);
    /// assert_eq!(b.center(), center);
    /// ```
    pub fn around(center: LatLng, radius_m: f64) -> BoundingBox {
        let ne = center.offset_m(radius_m, radius_m);
        let sw = center.offset_m(-radius_m, -radius_m);
        BoundingBox::new(sw.lat, sw.lng, ne.lat, ne.lng)
    }

    /// Whether the box is valid. Its edges must be finite and on the
    /// earth, with south below north and west before east.
    ///
    /// ```
    /// use sokkel_roads::BoundingBox;
    ///
    /// assert!(BoundingBox::new(1.0, 2.0, 3.0, 4.0).is_valid());
    /// assert!(!BoundingBox::new(3.0, 2.0, 1.0, 4.0).is_valid());
    /// ```
    pub fn is_valid(&self) -> bool {
        ll(self.south, self.west).is_valid()
            && ll(self.north, self.east).is_valid()
            && self.south < self.north
            && self.west < self.east
    }

    /// Whether `p` is inside the box or on its edge.
    ///
    /// ```
    /// use sokkel_roads::{BoundingBox, ll};
    ///
    /// let b = BoundingBox::new(1.0, 2.0, 3.0, 4.0);
    /// assert!(b.contains(ll(1.0, 2.0)));
    /// assert!(!b.contains(ll(0.9, 2.5)));
    /// ```
    pub fn contains(&self, p: LatLng) -> bool {
        (self.south..=self.north).contains(&p.lat) && (self.west..=self.east).contains(&p.lng)
    }

    /// The middle of the box.
    ///
    /// ```
    /// use sokkel_roads::{BoundingBox, ll};
    ///
    /// assert_eq!(BoundingBox::new(1.0, 2.0, 3.0, 4.0).center(), ll(2.0, 3.0));
    /// ```
    pub fn center(&self) -> LatLng {
        ll(
            f64::midpoint(self.south, self.north),
            f64::midpoint(self.west, self.east),
        )
    }

    /// The box cut into equal tiles, at most `max_deg` degrees across each
    /// way, row by row from the south-west. The tiles are small enough for
    /// a busy server to answer. A box smaller than that is one tile.
    ///
    /// ```
    /// use sokkel_roads::BoundingBox;
    ///
    /// let b = BoundingBox::new(10.0, 20.0, 10.1, 20.05);
    /// let tiles = b.tiles(0.04);
    /// assert_eq!(tiles.len(), 3 * 2); // three rows of two
    /// assert_eq!((tiles[0].south, tiles[0].west), (10.0, 20.0));
    /// assert!((tiles[5].north - 10.1).abs() < 1e-12);
    /// assert_eq!(BoundingBox::new(0.0, 0.0, 0.01, 0.01).tiles(0.04).len(), 1);
    /// ```
    pub fn tiles(&self, max_deg: f64) -> Vec<BoundingBox> {
        let BoundingBox {
            south: s,
            west: w,
            north: n,
            east: e,
        } = *self;
        let count = |span: f64| {
            let k = (span / max_deg).ceil();
            if k.is_finite() && k >= 1.0 {
                k as usize
            } else {
                1
            }
        };
        let (rows, cols) = (count(n - s), count(e - w));
        let (dlat, dlng) = ((n - s) / rows as f64, (e - w) / cols as f64);
        (0..rows)
            .flat_map(|i| {
                (0..cols).map(move |j| BoundingBox {
                    south: s + i as f64 * dlat,
                    west: w + j as f64 * dlng,
                    north: s + (i + 1) as f64 * dlat,
                    east: w + (j + 1) as f64 * dlng,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kilometer_north_or_east_is_a_kilometer() {
        let a = ll(59.91, 10.75);
        assert!((a.distance_m(a.offset_m(1000.0, 0.0)) - 1000.0).abs() < 1.0);
        assert!((a.distance_m(a.offset_m(0.0, 1000.0)) - 1000.0).abs() < 1.0);
    }

    #[test]
    fn paths_measure_and_interpolate() {
        let a = ll(-12.05, -77.04);
        let b = a.offset_m(300.0, 0.0);
        let c = b.offset_m(0.0, 400.0);
        let p = Path::through(vec![a, b, c]).unwrap();
        assert!((p.length_m() - 700.0).abs() < 1.0);
        assert!(p.at(150.0).distance_m(a.offset_m(150.0, 0.0)) < 1.0);
        assert_eq!(p.at(-5.0), a);
        assert_eq!(p.at(1e9), c);
        assert_eq!(*p.remaining(500.0).last().unwrap(), c);
        assert_eq!(p.remaining(1e9), vec![c]);
    }

    #[test]
    fn tiles_cover_the_box_without_gaps() {
        let b = BoundingBox::new(-1.0, 179.0, 0.05, 179.9);
        let tiles = b.tiles(0.25);
        assert_eq!(tiles.len(), 5 * 4);
        for pair in tiles.windows(2) {
            if pair[0].south.to_bits() == pair[1].south.to_bits() {
                assert!((pair[0].east - pair[1].west).abs() < 1e-12);
            }
        }
        assert_eq!(b.tiles(0.0).len(), 1, "a nonsense size is one tile");
    }
}
