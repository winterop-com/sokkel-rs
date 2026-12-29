//! Prints a file in colors in the terminal:
//! `cargo run --example print -- src/lib.rs`

use std::error::Error;
use std::path::Path;

use sokkel_highlight::{Kind, Language, tokens};

/// The number of a color in the terminal.
fn color(kind: Kind) -> u8 {
    match kind {
        Kind::Comment => 90,
        Kind::String => 32,
        Kind::Number | Kind::Constant => 33,
        Kind::Keyword => 35,
        Kind::Type => 36,
        Kind::Function | Kind::Key => 34,
        Kind::Attribute | Kind::Variable => 31,
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).ok_or("give the path of a file")?;
    let text = std::fs::read_to_string(&path)?;
    let name = Path::new(&path).file_name().unwrap_or_default();
    let language = Language::find(&name.to_string_lossy(), &text);

    let mut end = 0;
    for token in language
        .map(|language| tokens(&text, language))
        .unwrap_or_default()
    {
        print!("{}", &text[end..token.range.start]);
        end = token.range.end;
        print!("\x1b[{}m{}\x1b[0m", color(token.kind), &text[token.range]);
    }
    print!("{}", &text[end..]);
    Ok(())
}
