//! Fetching an area's streets from Overpass, the query service of
//! OpenStreetMap: in tiles, from one server or the next, with retries and
//! waits between rounds. The `fetch` feature.
//!
//! The public Overpass servers are shared and run by volunteers. Their
//! rules: say who is asking (the `user_agent` header: the application's
//! name and how to reach its makers), ask for small areas, do not ask for
//! the same thing again and again (keep the graph, with
//! [`RoadGraph::to_bytes`]), and back off when they are busy.
//! An application that asks often runs its own server and names it with
//! [`Overpass::servers`].

use std::fmt;
use std::time::Duration;

use crate::graph::RoadGraph;
use crate::osm::{GraphBuilder, Response, Speeds, query};
use crate::position::BoundingBox;

/// The public Overpass servers tried by default, in turn.
///
/// ```
/// assert!(sokkel_roads::fetch::PUBLIC_SERVERS[0].starts_with("https://"));
/// ```
pub const PUBLIC_SERVERS: [&str; 2] = [
    "https://overpass-api.de/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
];

/// The default size of a tile, in degrees each way (about 4.5 km north to
/// south): an area a busy public server answers.
///
/// ```
/// assert_eq!(sokkel_roads::fetch::DEFAULT_TILE_DEG, 0.04);
/// ```
pub const DEFAULT_TILE_DEG: f64 = 0.04;

/// Why a fetch failed.
///
/// ```
/// use sokkel_roads::fetch::FetchError;
///
/// let e = FetchError::NoAnswer { tile: 2, last: "https://example.org: 504".into() };
/// assert_eq!(e.to_string(), "no Overpass server answered for tile 2: https://example.org: 504");
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum FetchError {
    /// The area is not a valid box.
    BadArea,
    /// Every server failed every round for a tile: `last` is the last
    /// server's failure.
    NoAnswer {
        /// The tile, counted from 0.
        tile: usize,
        /// The last failure, with its server.
        last: String,
    },
    /// The HTTP client could not be made (its TLS backend).
    Client(reqwest::Error),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::BadArea => f.write_str("the area is not a box on the earth"),
            FetchError::NoAnswer { tile, last } => {
                write!(f, "no Overpass server answered for tile {tile}: {last}")
            }
            FetchError::Client(e) => write!(f, "making the HTTP client: {e}"),
        }
    }
}

impl std::error::Error for FetchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FetchError::Client(e) => Some(e),
            _ => None,
        }
    }
}

/// A client of Overpass servers: which to ask, how to say who is asking,
/// how often to try and how long to wait.
///
/// ```no_run
/// use sokkel_roads::BoundingBox;
/// use sokkel_roads::fetch::Overpass;
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let overpass = Overpass::new("street-map-example/0.1 (maps@example.org)")?;
/// let area = BoundingBox::new(48.85, 2.28, 48.87, 2.31);
/// let graph = overpass
///     .fetch_area(area, |done, total| println!("{done} of {total} tiles"))
///     .await?;
/// std::fs::write("area.road", graph.to_bytes())?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
pub struct Overpass {
    http: reqwest::Client,
    user_agent: String,
    servers: Vec<String>,
    speeds: Speeds,
    tile_deg: f64,
    rounds: u32,
    first_wait: Duration,
    timeout: Duration,
}

impl Overpass {
    /// A client of the [`PUBLIC_SERVERS`] that sends `user_agent` with
    /// every request: the application's name and version, and how to reach
    /// its makers, as the servers' rules ask. It fetches roads for cars, in
    /// tiles of [`DEFAULT_TILE_DEG`], in four rounds over the servers
    /// waiting 10, 20 and 40 seconds between them, each request taking up
    /// to five minutes.
    ///
    /// # Errors
    ///
    /// [`FetchError::Client`] when the HTTP client cannot be made (its TLS
    /// backend fails to start).
    ///
    /// ```
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let overpass = Overpass::new("street-map-example/0.1 (maps@example.org)")?;
    /// # Ok::<(), sokkel_roads::fetch::FetchError>(())
    /// ```
    pub fn new(user_agent: impl Into<String>) -> Result<Overpass, FetchError> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(FetchError::Client)?;
        Ok(Overpass::with_client(http, user_agent))
    }

    /// The same, on an HTTP client the application already has (its
    /// connection pool, proxy and TLS settings). The `user_agent` is still
    /// sent with every request.
    ///
    /// ```
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let http = reqwest::Client::new();
    /// let overpass = Overpass::with_client(http, "street-map-example/0.1 (maps@example.org)");
    /// ```
    pub fn with_client(http: reqwest::Client, user_agent: impl Into<String>) -> Overpass {
        Overpass {
            http,
            user_agent: user_agent.into(),
            servers: PUBLIC_SERVERS.iter().map(|s| (*s).to_owned()).collect(),
            speeds: Speeds::car(),
            tile_deg: DEFAULT_TILE_DEG,
            rounds: 4,
            first_wait: Duration::from_secs(10),
            timeout: Duration::from_secs(300),
        }
    }

    /// Ask these servers instead, in turn (each an interpreter's URL, such
    /// as `https://overpass.example.org/api/interpreter`). An empty list
    /// keeps the ones there were.
    ///
    /// ```
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let ours = Overpass::with_client(reqwest::Client::new(), "app/1.0")
    ///     .servers(["http://127.0.0.1:12345/api/interpreter"]);
    /// ```
    pub fn servers<S: Into<String>>(mut self, servers: impl IntoIterator<Item = S>) -> Overpass {
        let list: Vec<String> = servers.into_iter().map(Into::into).collect();
        if !list.is_empty() {
            self.servers = list;
        }
        self
    }

    /// Fetch the road classes of `speeds`, at their speeds, instead of
    /// [`Speeds::car`].
    ///
    /// ```
    /// use sokkel_roads::fetch::Overpass;
    /// use sokkel_roads::osm::Speeds;
    ///
    /// let main_roads = Overpass::with_client(reqwest::Client::new(), "app/1.0")
    ///     .speeds(Speeds::car().without("service").without("living_street"));
    /// ```
    pub fn speeds(mut self, speeds: Speeds) -> Overpass {
        self.speeds = speeds;
        self
    }

    /// Cut areas into tiles at most `deg` degrees across (at least a
    /// thousandth).
    ///
    /// ```
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let small_tiles = Overpass::with_client(reqwest::Client::new(), "app/1.0").tile_deg(0.02);
    /// ```
    pub fn tile_deg(mut self, deg: f64) -> Overpass {
        self.tile_deg = if deg.is_finite() {
            deg.max(0.001)
        } else {
            DEFAULT_TILE_DEG
        };
        self
    }

    /// Try each server up to `rounds` times (at least once), waiting
    /// `first_wait` after the first round and twice as long after each
    /// one after that.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let patient = Overpass::with_client(reqwest::Client::new(), "app/1.0")
    ///     .retries(6, Duration::from_secs(30));
    /// ```
    pub fn retries(mut self, rounds: u32, first_wait: Duration) -> Overpass {
        self.rounds = rounds.max(1);
        self.first_wait = first_wait;
        self
    }

    /// Give up on a request after `timeout` (the query itself asks the
    /// server for at most three minutes).
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let hasty = Overpass::with_client(reqwest::Client::new(), "app/1.0")
    ///     .timeout(Duration::from_secs(60));
    /// ```
    pub fn timeout(mut self, timeout: Duration) -> Overpass {
        self.timeout = timeout;
        self
    }

    /// The tiles [`Overpass::fetch_area`] cuts `area` into, for an
    /// application that fetches them one by one with
    /// [`Overpass::fetch_tile`] (to record its progress, or spread the
    /// work out).
    ///
    /// ```
    /// use sokkel_roads::BoundingBox;
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// let overpass = Overpass::with_client(reqwest::Client::new(), "app/1.0");
    /// assert_eq!(overpass.tiles(BoundingBox::new(48.80, 2.25, 48.90, 2.40)).len(), 3 * 4);
    /// ```
    pub fn tiles(&self, area: BoundingBox) -> Vec<BoundingBox> {
        area.tiles(self.tile_deg)
    }

    /// One tile's roads: the query for it, asked of each server in turn,
    /// round after round, until one answers in full. `index` only names it
    /// in the error.
    ///
    /// # Errors
    ///
    /// [`FetchError::BadArea`] for a tile that is not a box on the earth,
    /// and [`FetchError::NoAnswer`] when every round failed on every server
    /// (an HTTP error, a body that is not Overpass's JSON, or an answer the
    /// server cut short).
    ///
    /// ```no_run
    /// use sokkel_roads::BoundingBox;
    /// use sokkel_roads::fetch::Overpass;
    /// use sokkel_roads::osm::GraphBuilder;
    ///
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// let overpass = Overpass::new("street-map-example/0.1 (maps@example.org)")?;
    /// let mut builder = GraphBuilder::default();
    /// let tiles = overpass.tiles(BoundingBox::new(48.85, 2.28, 48.87, 2.31));
    /// for (i, tile) in tiles.iter().enumerate() {
    ///     let answer = overpass.fetch_tile(*tile, i).await?;
    ///     builder.add(answer.elements);
    ///     // record the progress somewhere lasting
    /// }
    /// let graph = builder.build();
    /// # Ok(()) }
    /// ```
    pub async fn fetch_tile(
        &self,
        tile: BoundingBox,
        index: usize,
    ) -> Result<Response, FetchError> {
        if !tile.is_valid() {
            return Err(FetchError::BadArea);
        }
        let q = query(tile, &self.speeds);
        let mut last = String::new();
        for round in 0..self.rounds {
            if round > 0 {
                tokio::time::sleep(self.first_wait * 2u32.saturating_pow(round - 1)).await;
            }
            for url in &self.servers {
                match self.ask(url, &q).await {
                    Ok(answer) => return Ok(answer),
                    Err(e) => last = format!("{url}: {e}"),
                }
            }
        }
        Err(FetchError::NoAnswer { tile: index, last })
    }

    async fn ask(&self, url: &str, q: &str) -> Result<Response, String> {
        let res = self
            .http
            .post(url)
            .header(reqwest::header::USER_AGENT, &self.user_agent)
            .form(&[("data", q)])
            .timeout(self.timeout)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| e.to_string())?;
        let body = res.bytes().await.map_err(|e| e.to_string())?;
        let answer = Response::from_json(&body).map_err(|e| e.to_string())?;
        match answer.failure() {
            Some(why) => Err(why.to_owned()),
            None => Ok(answer),
        }
    }

    /// The roads of `area`, fetched tile by tile (one at a time, to spare
    /// the servers) and joined into one graph. `progress` is told how many
    /// tiles are done of how many, before each and at the end.
    ///
    /// # Errors
    ///
    /// [`FetchError::BadArea`] for an area that is not a box on the earth,
    /// and [`FetchError::NoAnswer`] for the first tile no server answered:
    /// the tiles before it are lost with it.
    ///
    /// ```no_run
    /// use sokkel_roads::{BoundingBox, ll};
    /// use sokkel_roads::fetch::Overpass;
    ///
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// let overpass = Overpass::new("street-map-example/0.1 (maps@example.org)")?;
    /// let area = BoundingBox::around(ll(48.8584, 2.2945), 1_500.0);
    /// let graph = overpass.fetch_area(area, |_, _| {}).await?;
    /// println!("{} points, {} segments", graph.node_count(), graph.segment_count());
    /// # Ok(()) }
    /// ```
    pub async fn fetch_area(
        &self,
        area: BoundingBox,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<RoadGraph, FetchError> {
        if !area.is_valid() {
            return Err(FetchError::BadArea);
        }
        let tiles = self.tiles(area);
        let mut builder = GraphBuilder::new(self.speeds.clone());
        for (i, tile) in tiles.iter().enumerate() {
            progress(i, tiles.len());
            builder.add(self.fetch_tile(*tile, i).await?.elements);
        }
        progress(tiles.len(), tiles.len());
        Ok(builder.build())
    }
}
