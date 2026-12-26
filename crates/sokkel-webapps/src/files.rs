//! Where an app's files come from: the [`Files`] trait, a build kept in
//! memory ([`MemoryFiles`]), and, with the `rust-embed` feature, a build
//! compiled into the binary ([`Embedded`]).

use std::borrow::Cow;
use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// One file of a build: its bytes and their SHA-256, from which its ETag
/// is made.
///
/// ```
/// use sokkel_webapps::File;
///
/// let file = File::new(b"body { margin: 0 }".to_vec());
/// assert_eq!(&*file.data, b"body { margin: 0 }");
/// assert_eq!(file.sha256, File::new(b"body { margin: 0 }".to_vec()).sha256);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// The file's bytes. They are borrowed from the binary if it was
    /// compiled in.
    pub data: Cow<'static, [u8]>,
    /// The SHA-256 of [`data`](File::data).
    pub sha256: [u8; 32],
}

impl File {
    /// A file of `data`. Its hash is computed.
    ///
    /// ```
    /// use sokkel_webapps::File;
    ///
    /// let page = File::new(&b"<!doctype html>"[..]);
    /// assert_eq!(page.data.len(), 15);
    /// ```
    pub fn new(data: impl Into<Cow<'static, [u8]>>) -> File {
        let data = data.into();
        let sha256 = Sha256::digest(&data).into();
        File { data, sha256 }
    }

    /// A file of `data` whose SHA-256 is already known, such as from a
    /// build that is compiled in.
    ///
    /// ```
    /// use sokkel_webapps::File;
    ///
    /// let known = File::new(&b"a"[..]).sha256;
    /// let file = File::with_sha256(&b"a"[..], known);
    /// assert_eq!(file, File::new(&b"a"[..]));
    /// ```
    pub fn with_sha256(data: impl Into<Cow<'static, [u8]>>, sha256: [u8; 32]) -> File {
        File {
            data: data.into(),
            sha256,
        }
    }
}

/// The files of one web app's build, by their path in it: `index.html`,
/// `assets/index-4f2a1c.js`. A path has no leading `/`.
///
/// [`MemoryFiles`] holds files that are given to it. [`Embedded`] (the
/// `rust-embed` feature) holds a build that is compiled into the binary.
/// Implement this trait for any other source.
///
/// ```
/// use sokkel_webapps::{File, Files};
///
/// /// A build of one page.
/// struct OnePage;
///
/// impl Files for OnePage {
///     fn file(&self, path: &str) -> Option<File> {
///         (path == "index.html").then(|| File::new(&b"<!doctype html><p>Hello</p>"[..]))
///     }
/// }
///
/// assert!(OnePage.file("index.html").is_some());
/// assert!(OnePage.file("assets/app.js").is_none());
/// ```
pub trait Files: Send + Sync + 'static {
    /// The file at `path`, if the build has it.
    ///
    /// ```
    /// use sokkel_webapps::{Files, MemoryFiles};
    ///
    /// let files = MemoryFiles::new().with("index.html", "<!doctype html>");
    /// assert!(files.file("index.html").is_some());
    /// ```
    fn file(&self, path: &str) -> Option<File>;
}

/// A build held in memory, with files given by path. Use it for tests, for
/// one or two pages written in the program, or for files read at start-up.
///
/// ```
/// use sokkel_webapps::{Files, MemoryFiles};
///
/// let files = MemoryFiles::new()
///     .with("index.html", "<!doctype html><script src=\"./assets/app-1a2b.js\"></script>")
///     .with("assets/app-1a2b.js", "console.log('hello')");
/// assert_eq!(&*files.file("assets/app-1a2b.js").unwrap().data, b"console.log('hello')");
/// ```
#[derive(Clone, Debug, Default)]
pub struct MemoryFiles {
    files: BTreeMap<String, File>,
}

impl MemoryFiles {
    /// No files.
    ///
    /// ```
    /// use sokkel_webapps::{Files, MemoryFiles};
    ///
    /// assert!(MemoryFiles::new().file("index.html").is_none());
    /// ```
    pub fn new() -> MemoryFiles {
        MemoryFiles::default()
    }

    /// These files with `data` at `path` (no leading `/`). It replaces a
    /// file that is already there.
    ///
    /// ```
    /// use sokkel_webapps::{Files, MemoryFiles};
    ///
    /// let files = MemoryFiles::new().with("robots.txt", "User-agent: *\nDisallow:\n");
    /// assert!(files.file("robots.txt").is_some());
    /// ```
    pub fn with(mut self, path: impl Into<String>, data: impl Into<Vec<u8>>) -> MemoryFiles {
        self.insert(path, data);
        self
    }

    /// Put `data` at `path` (no leading `/`). It replaces a file that is
    /// already there.
    ///
    /// ```
    /// use sokkel_webapps::{Files, MemoryFiles};
    ///
    /// let mut files = MemoryFiles::new();
    /// files.insert("index.html", "<!doctype html>");
    /// assert!(files.file("index.html").is_some());
    /// ```
    pub fn insert(&mut self, path: impl Into<String>, data: impl Into<Vec<u8>>) {
        let path = path.into();
        let path = path.trim_start_matches('/').to_owned();
        self.files.insert(path, File::new(data.into()));
    }
}

impl Files for MemoryFiles {
    fn file(&self, path: &str) -> Option<File> {
        self.files.get(path).cloned()
    }
}

/// A build compiled into the binary by rust-embed's derive (the
/// `rust-embed` feature). It has the files of the folder that the derive
/// names. A release build borrows them from the binary. A debug build
/// reads them from the folder, so a rebuilt web app shows without a new
/// build of the server.
///
/// The derive comes from the re-exported
/// [`rust_embed`](crate::rust_embed), so a program needs no dependency of
/// its own on it. Name it in `crate_path`. With `allow_missing`, the
/// server builds even when the web app is not built. It then serves
/// nothing until the web app is built.
///
/// ```
/// use sokkel_webapps::rust_embed::Embed;
/// use sokkel_webapps::{Embedded, Files};
///
/// #[derive(Embed)]
/// #[folder = "examples/web"]
/// #[crate_path = "sokkel_webapps::rust_embed"]
/// struct Build;
///
/// let files = Embedded::<Build>::new();
/// assert!(files.file("index.html").is_some());
/// ```
#[cfg(feature = "rust-embed")]
pub struct Embedded<E> {
    build: std::marker::PhantomData<fn() -> E>,
}

#[cfg(feature = "rust-embed")]
impl<E: rust_embed::RustEmbed> Embedded<E> {
    /// The files of the build `E`.
    ///
    /// ```
    /// use sokkel_webapps::rust_embed::Embed;
    /// use sokkel_webapps::Embedded;
    ///
    /// #[derive(Embed)]
    /// #[folder = "examples/web"]
    /// #[crate_path = "sokkel_webapps::rust_embed"]
    /// struct Build;
    ///
    /// let files = Embedded::<Build>::new();
    /// # drop(files);
    /// ```
    pub fn new() -> Embedded<E> {
        Embedded {
            build: std::marker::PhantomData,
        }
    }
}

#[cfg(feature = "rust-embed")]
impl<E: rust_embed::RustEmbed> Default for Embedded<E> {
    fn default() -> Self {
        Embedded::new()
    }
}

#[cfg(feature = "rust-embed")]
impl<E> std::fmt::Debug for Embedded<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Embedded")
    }
}

#[cfg(feature = "rust-embed")]
impl<E: rust_embed::RustEmbed + 'static> Files for Embedded<E> {
    fn file(&self, path: &str) -> Option<File> {
        let found = E::get(path)?;
        Some(File::with_sha256(found.data, found.metadata.sha256_hash()))
    }
}
