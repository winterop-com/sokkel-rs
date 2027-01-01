//! Prints the tree of a file, with the lines of each node.
//!
//! Run `cargo run --example tree -- FILE`. Without a file, it reads a short text.

use sokkel_markdown::{Node, Options, parse_with};

const TEXT: &str = "# Moons\n\nThe *largest* is [Ganymede](/ganymede).\n\n- [x] Io\n- [ ] Europa\n";

fn print(node: &Node, level: usize) {
    let value: String = node
        .kind
        .value()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect();
    println!(
        "{:indent$}{} {}-{} {value:?}",
        "",
        node.kind.name(),
        node.place.start.line,
        node.place.end.line,
        indent = level * 2,
    );
    for child in &node.children {
        print(child, level + 1);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = match std::env::args().nth(1) {
        Some(file) => std::fs::read_to_string(file)?,
        None => TEXT.to_owned(),
    };
    let options = Options {
        math: true,
        frontmatter: true,
        ..Options::default()
    };
    print(&parse_with(&text, &options)?, 0);
    Ok(())
}
