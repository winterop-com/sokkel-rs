//! Prints the table of contents of a file, and each link without a scheme.
//!
//! Run `cargo run --example headings -- FILE`. Without a file, it reads a short text.

use sokkel_markdown::{Kind, parse};

const TEXT: &str =
    "# Moons\n\n## Of Jupiter\n\nSee [Io](io.md).\n\n## Of Saturn\n\nSee [Titan](titan.md).\n";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = match std::env::args().nth(1) {
        Some(file) => std::fs::read_to_string(file)?,
        None => TEXT.to_owned(),
    };
    parse(&text)?.each(&mut |node| match &node.kind {
        Kind::Heading { depth } => {
            let indent = usize::from(*depth - 1) * 2;
            println!("{:indent$}{}", "", node.plain_text());
        }
        Kind::Link { url, .. } if !url.contains(':') => {
            println!("line {}: a link to {url}", node.place.start.line);
        }
        _ => {}
    });
    Ok(())
}
