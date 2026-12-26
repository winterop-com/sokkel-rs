//! The graph as bytes: a compact binary format with a version header, for
//! keeping a graph between runs instead of fetching it again.

use std::fmt;

use crate::graph::{FALLBACK_SPEED_KMH, NO_NAME, RawSegment, RoadGraph};
use crate::position::{LatLng, ll};

/// The version of the format that [`RoadGraph::to_bytes`] writes.
///
/// ```
/// assert_eq!(sokkel_roads::FORMAT_VERSION, 2);
/// ```
pub const FORMAT_VERSION: u32 = 2;

/// The first bytes of a graph in format version 2 and later.
const MAGIC: &[u8; 4] = b"STRG";
/// The first bytes of a graph in format version 1, which had no version
/// number.
const MAGIC_V1: &[u8; 4] = b"ROAD";
/// A one-way segment, in a segment's flags.
const ONE_WAY: u8 = 1;

/// Why bytes are not a street graph.
///
/// ```
/// use sokkel_roads::{ReadError, RoadGraph};
///
/// assert_eq!(RoadGraph::from_bytes(b"GIF89a").unwrap_err(), ReadError::NotAGraph);
/// assert_eq!(
///     RoadGraph::from_bytes(b"STRG\x09\0\0\0").unwrap_err(),
///     ReadError::UnsupportedVersion(9)
/// );
/// assert_eq!(RoadGraph::from_bytes(b"STRG\x02\0\0\0\x05").unwrap_err(), ReadError::Truncated);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadError {
    /// They do not start as a graph must start.
    NotAGraph,
    /// A version of the format this one cannot read: a newer one.
    UnsupportedVersion(u32),
    /// They end before the graph does, or continue after it.
    Truncated,
    /// They are inconsistent: a segment's end or name out of range, or
    /// flags this version does not know.
    Corrupt(&'static str),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::NotAGraph => f.write_str("not a street graph"),
            ReadError::UnsupportedVersion(v) => write!(
                f,
                "street graph format version {v} is not supported (this reads 1 to {FORMAT_VERSION})"
            ),
            ReadError::Truncated => f.write_str("the street graph is cut short or too long"),
            ReadError::Corrupt(why) => write!(f, "the street graph is corrupt: {why}"),
        }
    }
}

impl std::error::Error for ReadError {}

/// Reads little-endian numbers from the front of a slice.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ReadError> {
        let end = self.at.checked_add(n).ok_or(ReadError::Truncated)?;
        let s = self.b.get(self.at..end).ok_or(ReadError::Truncated)?;
        self.at = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, ReadError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ReadError> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn u32(&mut self) -> Result<u32, ReadError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn i32(&mut self) -> Result<i32, ReadError> {
        Ok(self.u32()? as i32)
    }

    fn rest(&self) -> usize {
        self.b.len() - self.at
    }

    /// A count of items at least `size` bytes each, refused when the bytes
    /// left cannot hold them (so a corrupt count allocates nothing).
    fn count(&mut self, size: usize) -> Result<usize, ReadError> {
        let n = self.u32()? as usize;
        if n.saturating_mul(size) > self.rest() {
            return Err(ReadError::Truncated);
        }
        Ok(n)
    }

    fn position(&mut self) -> Result<LatLng, ReadError> {
        let lat = f64::from(self.i32()?) / 1e6;
        let lng = f64::from(self.i32()?) / 1e6;
        let p = ll(lat, lng);
        if p.is_valid() {
            Ok(p)
        } else {
            Err(ReadError::Corrupt("a point is not on the earth"))
        }
    }
}

fn micro(v: f64) -> [u8; 4] {
    ((v * 1e6).round() as i32).to_le_bytes()
}

impl RoadGraph {
    /// The graph as bytes in the current format ([`FORMAT_VERSION`]). Keep
    /// them in a file (such as `.road`), and read them back with
    /// [`RoadGraph::from_bytes`].
    ///
    /// Positions are kept to the millionth of a degree (about 11 cm). A
    /// graph from [`GraphBuilder`](crate::osm::GraphBuilder) is already
    /// rounded to that, and reads back the same.
    ///
    /// The layout, every number little-endian:
    ///
    /// | Part | Contents |
    /// |---|---|
    /// | Header | `STRG`, the version (`u32`), how many points, segments and names (`u32` each) |
    /// | Points | Latitude and longitude in millionths of a degree (`i32` each) |
    /// | Segments | The two ends' indexes (`u32` each), the name's index (`u32`, `u32::MAX` for none), the speed in km/h (`u8`), flags (`u8`: 1 for one-way, from the first end to the second) |
    /// | Names | Each as its length in bytes (`u16`) and UTF-8 |
    ///
    /// Version 1 started with `ROAD` and had no version number. It kept no
    /// one-way rules or speeds. It is still read.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::RoadGraph;
    ///
    /// let bytes = town.to_bytes();
    /// assert_eq!(&bytes[..4], b"STRG");
    /// let again = RoadGraph::from_bytes(&bytes)?;
    /// assert_eq!(again.to_bytes(), bytes);
    /// assert_eq!(again.node_count(), town.node_count());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn to_bytes(&self) -> Vec<u8> {
        let (pos, segments, names) = self.raw_parts();
        let mut b = Vec::with_capacity(20 + pos.len() * 8 + self.segment_count() * 14);
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        b.extend_from_slice(&(pos.len() as u32).to_le_bytes());
        b.extend_from_slice(&(self.segment_count() as u32).to_le_bytes());
        b.extend_from_slice(&(names.len() as u32).to_le_bytes());
        for p in pos {
            b.extend_from_slice(&micro(p.lat));
            b.extend_from_slice(&micro(p.lng));
        }
        for s in segments {
            b.extend_from_slice(&s.from.to_le_bytes());
            b.extend_from_slice(&s.to.to_le_bytes());
            b.extend_from_slice(&s.name.to_le_bytes());
            b.push(s.kmh);
            b.push(if s.one_way { ONE_WAY } else { 0 });
        }
        for name in names {
            let utf8 = name.as_bytes();
            // A name longer than 64 KiB (none is) is cut at a character.
            let mut len = utf8.len().min(usize::from(u16::MAX));
            while !name.is_char_boundary(len) {
                len -= 1;
            }
            b.extend_from_slice(&(len as u16).to_le_bytes());
            b.extend_from_slice(&utf8[..len]);
        }
        b
    }

    /// Read a graph from bytes that [`RoadGraph::to_bytes`] wrote, in this
    /// version of the format or an earlier one. It checks everything. Any
    /// bytes give a graph or an error, never a panic.
    ///
    /// # Errors
    ///
    /// A [`ReadError`]: not a graph, a newer version of the format, cut
    /// short, or inconsistent.
    ///
    /// ```
    /// # let town = { let mut b = sokkel_roads::osm::GraphBuilder::default(); b.add(sokkel_roads::osm::Response::from_json(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/town.json")))?.elements); b.build() };
    /// use sokkel_roads::{ReadError, RoadGraph, ll};
    ///
    /// let path = std::env::temp_dir().join("sokkel-roads-doc-town.road");
    /// std::fs::write(&path, town.to_bytes())?;
    /// let kept = RoadGraph::from_bytes(&std::fs::read(&path)?)?;
    /// assert_eq!(kept.street_at(ll(45.0015, 7.0030)), Some("High Street"));
    ///
    /// let mut bytes = town.to_bytes();
    /// bytes.pop();
    /// assert_eq!(RoadGraph::from_bytes(&bytes).unwrap_err(), ReadError::Truncated);
    /// # std::fs::remove_file(&path)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_bytes(bytes: &[u8]) -> Result<RoadGraph, ReadError> {
        let mut r = Reader { b: bytes, at: 0 };
        let magic = r.take(4).map_err(|_| ReadError::NotAGraph)?;
        if magic == MAGIC_V1 {
            return read_v1(&mut r);
        }
        if magic != MAGIC {
            return Err(ReadError::NotAGraph);
        }
        let version = r.u32()?;
        if version != FORMAT_VERSION {
            return Err(ReadError::UnsupportedVersion(version));
        }
        let n = r.count(8)?;
        let m = r.count(14)?;
        let k = r.count(2)?;
        let pos = (0..n)
            .map(|_| r.position())
            .collect::<Result<Vec<_>, _>>()?;
        let mut segments = Vec::with_capacity(m);
        for _ in 0..m {
            let (from, to, name) = (r.u32()?, r.u32()?, r.u32()?);
            let (kmh, flags) = (r.u8()?, r.u8()?);
            if from as usize >= n || to as usize >= n {
                return Err(ReadError::Corrupt("a segment's end is not a point"));
            }
            if name != NO_NAME && name as usize >= k {
                return Err(ReadError::Corrupt("a segment's name is not a name"));
            }
            if kmh == 0 || flags & !ONE_WAY != 0 {
                return Err(ReadError::Corrupt("a segment's speed or flags"));
            }
            segments.push(RawSegment {
                from,
                to,
                name,
                kmh,
                one_way: flags & ONE_WAY != 0,
            });
        }
        let names = read_names(&mut r, k)?;
        if r.rest() != 0 {
            return Err(ReadError::Truncated);
        }
        Ok(RoadGraph::from_parts(pos, segments, names, version, true))
    }
}

fn read_names(r: &mut Reader<'_>, k: usize) -> Result<Vec<String>, ReadError> {
    (0..k)
        .map(|_| {
            let len = usize::from(r.u16()?);
            Ok(String::from_utf8_lossy(r.take(len)?).into_owned())
        })
        .collect()
}

/// Version 1: `ROAD`, how many points and segments, the points, the
/// segments as pairs of indexes, and optionally `NAME`, how many names, the
/// names, and each segment's name index. Every segment two-way, at
/// [`FALLBACK_SPEED_KMH`].
fn read_v1(r: &mut Reader<'_>) -> Result<RoadGraph, ReadError> {
    let n = r.count(8)?;
    let m = r.count(8)?;
    let pos = (0..n)
        .map(|_| r.position())
        .collect::<Result<Vec<_>, _>>()?;
    let mut segments = Vec::with_capacity(m);
    for _ in 0..m {
        let (from, to) = (r.u32()?, r.u32()?);
        if from as usize >= n || to as usize >= n {
            return Err(ReadError::Corrupt("a segment's end is not a point"));
        }
        segments.push(RawSegment {
            from,
            to,
            name: NO_NAME,
            kmh: FALLBACK_SPEED_KMH,
            one_way: false,
        });
    }
    if r.rest() == 0 {
        return Ok(RoadGraph::from_parts(pos, segments, Vec::new(), 1, false));
    }
    if r.take(4)? != b"NAME" {
        return Err(ReadError::Corrupt("expected the names"));
    }
    let k = r.count(2)?;
    let names = read_names(r, k)?;
    if r.rest() != m * 4 {
        return Err(ReadError::Truncated);
    }
    for s in &mut segments {
        let name = r.u32()?;
        if name != NO_NAME && name as usize >= k {
            return Err(ReadError::Corrupt("a segment's name is not a name"));
        }
        s.name = name;
    }
    Ok(RoadGraph::from_parts(pos, segments, names, 1, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 1 graph: three points in a line, two segments, one named.
    fn v1(names: bool) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"ROAD");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&2u32.to_le_bytes());
        for i in 0..3 {
            b.extend_from_slice(&micro(50.0 + f64::from(i) * 0.001));
            b.extend_from_slice(&micro(8.0));
        }
        for (a, c) in [(0u32, 1u32), (1, 2)] {
            b.extend_from_slice(&a.to_le_bytes());
            b.extend_from_slice(&c.to_le_bytes());
        }
        if names {
            b.extend_from_slice(b"NAME");
            b.extend_from_slice(&1u32.to_le_bytes());
            b.extend_from_slice(&4u16.to_le_bytes());
            b.extend_from_slice(b"Lane");
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&NO_NAME.to_le_bytes());
        }
        b
    }

    #[test]
    fn version_1_is_read_two_way_at_the_fallback_speed() {
        let g = RoadGraph::from_bytes(&v1(true)).unwrap();
        assert_eq!(
            (g.node_count(), g.segment_count(), g.format_version()),
            (3, 2, 1)
        );
        assert!(g.has_names());
        assert_eq!(g.street_at(ll(50.0005, 8.0)), Some("Lane"));
        assert!(
            g.segments()
                .all(|s| !s.one_way && s.speed_kmh == FALLBACK_SPEED_KMH)
        );
        let plain = RoadGraph::from_bytes(&v1(false)).unwrap();
        assert!(!plain.has_names());
        assert_eq!(plain.street_at(ll(50.0005, 8.0)), None);
        // Written again, it is version 2.
        let again = RoadGraph::from_bytes(&g.to_bytes()).unwrap();
        assert_eq!(again.format_version(), FORMAT_VERSION);
    }

    #[test]
    fn every_cut_of_the_bytes_is_refused_without_a_panic() {
        let g = RoadGraph::from_bytes(&v1(true)).unwrap();
        for bytes in [v1(true), g.to_bytes()] {
            for len in 0..bytes.len() {
                // Version 1 without its names is a graph of its own.
                if bytes[..len] == v1(false)[..] {
                    continue;
                }
                assert!(RoadGraph::from_bytes(&bytes[..len]).is_err(), "{len}");
            }
            for i in 0..bytes.len() {
                let mut flipped = bytes.clone();
                flipped[i] ^= 0xff;
                let _ = RoadGraph::from_bytes(&flipped);
            }
        }
    }

    #[test]
    fn a_huge_count_allocates_nothing() {
        let mut b = b"STRG".to_vec();
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(RoadGraph::from_bytes(&b).unwrap_err(), ReadError::Truncated);
    }
}
