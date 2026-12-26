//! A page's Content-Security-Policy: [`Policy`], and the hashes of a
//! page's inline scripts it lets in.

use sha2::{Digest, Sha256};

/// The Content-Security-Policy that every page of an app has. It says what
/// the page may load, run and talk to, and who may frame it.
///
/// [`new`](Policy::new) is strict. It is for an app built with Vite on
/// sokkel-ui:
///
/// | Directive | Sources |
/// |---|---|
/// | `default-src` | `'self'` |
/// | `script-src` | `'self'`, and each inline script of the page by its hash |
/// | `style-src` | `'self' 'unsafe-inline'`: components set inline styles |
/// | `img-src` | `'self' data: blob:` |
/// | `font-src` | `'self' data:` |
/// | `connect-src` | `'self'`: the API, and its WebSockets |
/// | `worker-src` | `'self' blob:` |
/// | `object-src` | `'none'` |
/// | `base-uri` | `'self'` |
/// | `form-action` | `'self'` |
/// | `frame-ancestors` | `'none'`: no page frames it |
///
/// A page runs the build's own script files and its inline scripts. An
/// example of an inline script is sokkel-ui's, which sets the appearance
/// before the page draws. The policy names each by its SHA-256, which is
/// read from the page when it is served. If a rebuild changes a script,
/// its hash also changes. Markup that gets into a page in some other way,
/// from data that the app shows, runs no script.
///
/// Each method adds sources to one directive. A source added to a
/// directive that was `'none'` replaces it. A bad source has a character
/// that is not printable ASCII, or a `;` or `,`, which would end the
/// directive. Such a source is not added, and neither are the others given
/// with it. Thus a bad source makes the policy narrower. It does not break
/// it or make it wider.
///
/// ```
/// use sokkel_webapps::Policy;
///
/// let policy = Policy::new()
///     .connect("https://tiles.example.org")
///     .image("https://tiles.example.org");
/// let header = policy.header("<!doctype html><script>document.documentElement.dataset.theme = 'dark'</script>");
/// assert!(header.contains("connect-src 'self' https://tiles.example.org;"));
/// assert!(header.contains("script-src 'self' 'sha256-"));
/// assert!(header.ends_with("frame-ancestors 'none'"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    directives: Vec<(String, Vec<String>)>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy::new()
    }
}

impl Policy {
    /// The strict policy in the table above.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// assert_eq!(
    ///     Policy::new().header(""),
    ///     "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    ///      img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; \
    ///      worker-src 'self' blob:; object-src 'none'; base-uri 'self'; form-action 'self'; \
    ///      frame-ancestors 'none'"
    /// );
    /// ```
    pub fn new() -> Policy {
        let directives = [
            ("default-src", &["'self'"][..]),
            ("script-src", &["'self'"]),
            ("style-src", &["'self'", "'unsafe-inline'"]),
            ("img-src", &["'self'", "data:", "blob:"]),
            ("font-src", &["'self'", "data:"]),
            ("connect-src", &["'self'"]),
            ("worker-src", &["'self'", "blob:"]),
            ("object-src", &["'none'"]),
            ("base-uri", &["'self'"]),
            ("form-action", &["'self'"]),
            ("frame-ancestors", &["'none'"]),
        ];
        Policy {
            directives: directives
                .iter()
                .map(|(name, sources)| {
                    let sources = sources.iter().map(|s| (*s).to_owned()).collect();
                    ((*name).to_owned(), sources)
                })
                .collect(),
        }
    }

    /// The policy with `sources` (one, or several split by spaces) added
    /// to the directive `name`. If the directive is not there, it is
    /// added. A name with anything but lowercase letters and dashes
    /// changes nothing. A bad source among `sources` also changes nothing.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().allow("media-src", "'self' https://media.example.org");
    /// assert!(policy.header("").contains("; media-src 'self' https://media.example.org"));
    /// ```
    pub fn allow(mut self, name: &str, sources: &str) -> Policy {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return self;
        }
        let sources: Vec<String> = sources
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect();
        // One bad source and none are added: what follows a `;` would be
        // read as a directive of its own.
        if !sources.iter().all(|s| is_source(s)) {
            return self;
        }
        let at = match self.directives.iter().position(|(n, _)| n == name) {
            Some(at) => at,
            None => {
                self.directives.push((name.to_owned(), Vec::new()));
                self.directives.len() - 1
            }
        };
        let list = &mut self.directives[at].1;
        if !sources.is_empty() && list.iter().any(|s| s == "'none'") {
            list.clear();
        }
        for source in sources {
            if !list.contains(&source) {
                list.push(source);
            }
        }
        self
    }

    /// The policy without the directive `name`. The browser then uses
    /// `default-src` for it. A directive with no such fallback, such as
    /// `frame-ancestors`, then allows anything.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().without("worker-src");
    /// assert!(!policy.header("").contains("worker-src"));
    /// ```
    pub fn without(mut self, name: &str) -> Policy {
        self.directives.retain(|(n, _)| n != name);
        self
    }

    /// Hosts that the page may send requests to, in addition to its own:
    /// `connect-src`.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().connect("https://tiles.example.org https://api.example.org");
    /// assert!(policy.header("").contains("connect-src 'self' https://tiles.example.org https://api.example.org;"));
    /// ```
    pub fn connect(self, sources: &str) -> Policy {
        self.allow("connect-src", sources)
    }

    /// Where images may come from, in addition to its own host: `img-src`.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// assert!(Policy::new().image("*").header("").contains("img-src 'self' data: blob: *;"));
    /// ```
    pub fn image(self, sources: &str) -> Policy {
        self.allow("img-src", sources)
    }

    /// Where scripts may come from, in addition to its own host:
    /// `script-src`. Each source is code that runs with the reader's
    /// session.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().script("https://cdn.example.org/widget.js");
    /// assert!(policy.header("").contains("script-src 'self' https://cdn.example.org/widget.js;"));
    /// ```
    pub fn script(self, sources: &str) -> Policy {
        self.allow("script-src", sources)
    }

    /// Where styles may come from: `style-src`.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().style("https://fonts.example.org");
    /// assert!(policy.header("").contains("style-src 'self' 'unsafe-inline' https://fonts.example.org;"));
    /// ```
    pub fn style(self, sources: &str) -> Policy {
        self.allow("style-src", sources)
    }

    /// Where fonts may come from: `font-src`.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().font("https://fonts.example.org");
    /// assert!(policy.header("").contains("font-src 'self' data: https://fonts.example.org;"));
    /// ```
    pub fn font(self, sources: &str) -> Policy {
        self.allow("font-src", sources)
    }

    /// Pages that may frame this one: `frame-ancestors`. It is `'none'`
    /// until one is given. Another site that frames a page can disguise
    /// it, to get a click that the person did not intend.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// let policy = Policy::new().framed_by("'self'");
    /// assert!(policy.header("").ends_with("frame-ancestors 'self'"));
    /// assert!(policy.forbids_framing() == false);
    /// ```
    pub fn framed_by(self, sources: &str) -> Policy {
        self.allow("frame-ancestors", sources)
    }

    /// Whether no page may frame this one (`frame-ancestors 'none'`).
    /// Pages then also have `X-Frame-Options: DENY`, for browsers that
    /// know only that header.
    ///
    /// ```
    /// use sokkel_webapps::Policy;
    ///
    /// assert!(Policy::new().forbids_framing());
    /// ```
    pub fn forbids_framing(&self) -> bool {
        self.directives
            .iter()
            .any(|(n, s)| n == "frame-ancestors" && s.len() == 1 && s[0] == "'none'")
    }

    /// The header's value for `page`, an HTML document. It is the policy,
    /// which lets in the page's inline scripts by their hash.
    ///
    /// ```
    /// use sokkel_webapps::{Policy, script_hash};
    ///
    /// let page = "<!doctype html><script>start()</script><script type=\"module\" src=\"./app.js\"></script>";
    /// let header = Policy::new().header(page);
    /// assert!(header.contains(&format!("script-src 'self' {};", script_hash("start()"))));
    /// ```
    pub fn header(&self, page: &str) -> String {
        let hashes: Vec<String> = inline_scripts(page).map(script_hash).collect();
        let mut out = String::new();
        for (name, sources) in &self.directives {
            if !out.is_empty() {
                out.push_str("; ");
            }
            out.push_str(name);
            let extra = if name == "script-src" {
                &hashes[..]
            } else {
                &[]
            };
            for source in sources.iter().chain(extra) {
                out.push(' ');
                out.push_str(source);
            }
        }
        out
    }
}

/// Whether `source` may stand in a directive: printable ASCII, and no
/// `;` or `,`, which would end the directive or the policy.
fn is_source(source: &str) -> bool {
    !source.is_empty()
        && source
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b';' && b != b',')
}

/// The contents of `page`'s inline scripts, in the order of the page. An
/// inline script is a `<script>` without a `src`. The contents are as the
/// browser hashes them.
///
/// ```
/// use sokkel_webapps::inline_scripts;
///
/// let page = r#"<script>a()</script><script type="module" src="/x.js"></script><SCRIPT type="module">b()</SCRIPT>"#;
/// assert_eq!(inline_scripts(page).collect::<Vec<_>>(), ["a()", "b()"]);
/// ```
pub fn inline_scripts(page: &str) -> impl Iterator<Item = &str> {
    let mut rest = page;
    std::iter::from_fn(move || {
        loop {
            let start = find_ignoring_case(rest, "<script")?;
            let after = &rest[start + "<script".len()..];
            // `<scripts>` or `<script-x>` is another element.
            if !after.starts_with(|c: char| c == '>' || c.is_ascii_whitespace() || c == '/') {
                rest = after;
                continue;
            }
            let close = after.find('>')?;
            let tag = &after[..close];
            let body = &after[close + 1..];
            let end = find_ignoring_case(body, "</script").unwrap_or(body.len());
            rest = &body[end..];
            if !has_src(tag) {
                return Some(&body[..end]);
            }
        }
    })
}

/// Whether a `<script` tag's attributes name a `src`.
fn has_src(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    tag.split(|c: char| c.is_ascii_whitespace() || c == '/')
        .any(|attribute| attribute == "src" || attribute.starts_with("src="))
}

/// Where `needle` (lowercase ASCII) starts in `haystack`, case aside.
fn find_ignoring_case(haystack: &str, needle: &str) -> Option<usize> {
    let (hay, needle) = (haystack.as_bytes(), needle.as_bytes());
    hay.windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// A script's source as a Content-Security-Policy names it:
/// `'sha256-<base64 of its SHA-256>'`.
///
/// ```
/// use sokkel_webapps::script_hash;
///
/// // The hash of an empty script, as browsers report it.
/// assert_eq!(script_hash(""), "'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU='");
/// ```
pub fn script_hash(script: &str) -> String {
    format!("'sha256-{}'", base64(&Sha256::digest(script)))
}

/// Standard base64, padded, as a CSP hash is written.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648() {
        for (input, out) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), out, "{input}");
        }
    }

    #[test]
    fn inline_scripts_skip_files_and_other_elements() {
        let page = "<scripts>no</scripts><script>one</script>\
                    <script defer src=\"a.js\"></script>\
                    <script type=\"module\" crossorigin src='./b.js'></script>\
                    <script data-src=\"x\">two</script>\
                    <script\n>three</script>";
        assert_eq!(
            inline_scripts(page).collect::<Vec<_>>(),
            ["one", "two", "three"]
        );
        // An unclosed script is hashed to the end of the page, as the
        // browser reads it.
        assert_eq!(inline_scripts("<script>open").collect::<Vec<_>>(), ["open"]);
        assert_eq!(inline_scripts("<p>none</p>").count(), 0);
    }

    #[test]
    fn a_bad_source_is_left_out_and_none_is_replaced() {
        let policy = Policy::new()
            .connect("https://ok.example.org")
            .connect("https://also.example.org https://bad.example.org;script-src *")
            .image("https://caf\u{e9}.example.org")
            .allow("Bad Name", "*")
            .allow("object-src", "https://plugins.example.org")
            .connect("https://ok.example.org");
        let header = policy.header("");
        assert!(
            header.contains("connect-src 'self' https://ok.example.org;"),
            "{header}"
        );
        assert!(!header.contains("example.org;script-src"), "{header}");
        assert!(!header.contains("also.example.org"), "{header}");
        assert!(!header.contains("caf"), "{header}");
        assert!(!header.contains("Bad Name"), "{header}");
        assert!(
            header.contains("object-src https://plugins.example.org;"),
            "{header}"
        );
        // An empty addition leaves 'none' alone.
        assert!(Policy::new().framed_by("").forbids_framing());
    }
}
