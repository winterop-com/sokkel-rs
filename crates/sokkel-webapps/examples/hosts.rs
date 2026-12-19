//! Two apps on one server: a shop at `/`, and an admin app walled off on
//! a host of its own, so a script injected into the shop cannot act with
//! an admin's sign-in. It answers a few requests and prints what each got.
//!
//! ```sh
//! cargo run -p sokkel-webapps --example hosts
//! ```

use sokkel_webapps::{MemoryFiles, Policy, WebApp, WebApps};

fn main() {
    let shop = WebApp::new(
        MemoryFiles::new()
            .with(
                "index.html",
                "<!doctype html><title>Shop</title>\
                 <script>document.documentElement.dataset.appearance = 'light'</script>\
                 <script type=\"module\" src=\"./assets/shop-5d1e.js\"></script>",
            )
            .with("assets/shop-5d1e.js", "console.log('shop')"),
    )
    // The shop shows products on a map.
    .policy(
        Policy::new()
            .connect("https://tiles.example.org")
            .image("https://tiles.example.org"),
    );
    let admin = WebApp::new(
        MemoryFiles::new()
            .with(
                "index.html",
                "<!doctype html><title>Admin</title><script type=\"module\" src=\"./assets/admin-9c0b.js\"></script>",
            )
            .with("assets/admin-9c0b.js", "console.log('admin')"),
    );
    let apps = WebApps::new()
        .at("/", shop)
        .on_host("admin.example.org", "/", admin);

    for (host, path) in [
        ("shop.example.org", "/"),
        ("shop.example.org", "/products/42"),
        ("shop.example.org", "/assets/shop-5d1e.js"),
        ("shop.example.org", "/assets/admin-9c0b.js"),
        ("shop.example.org", "/api/products"),
        ("admin.example.org", "/users/7"),
        ("admin.example.org", "/assets/shop-5d1e.js"),
    ] {
        let request = match http::Request::get(path).header("host", host).body(()) {
            Ok(request) => request,
            Err(e) => {
                eprintln!("{e}");
                return;
            }
        };
        let response = apps.answer(&request);
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
                .to_owned()
        };
        let title = String::from_utf8_lossy(response.body())
            .split("<title>")
            .nth(1)
            .and_then(|t| t.split('<').next())
            .unwrap_or("-")
            .to_owned();
        println!(
            "{host}{path}\n  {} {} (page: {title}), cache {}",
            response.status(),
            header("content-type"),
            header("cache-control"),
        );
        if response.headers().contains_key("content-security-policy") {
            println!("  policy: {}", header("content-security-policy"));
        }
    }
}
