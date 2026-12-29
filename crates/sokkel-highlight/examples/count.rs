//! Tells how much of a file is comments, strings and keywords. Without a
//! file, it lists the languages: `cargo run --example count -- src/lib.rs`

use std::error::Error;
use std::path::Path;

use sokkel_highlight::{Kind, Language, tokens};

fn main() -> Result<(), Box<dyn Error>> {
    let Some(path) = std::env::args().nth(1) else {
        for language in Language::all() {
            println!("{}", language.name);
        }
        return Ok(());
    };
    let text = std::fs::read_to_string(&path)?;
    let name = Path::new(&path).file_name().unwrap_or_default();
    let language = Language::find(&name.to_string_lossy(), &text).ok_or("no language")?;

    let tokens = tokens(&text, language);
    let bytes = |kind: Kind| -> usize {
        let of_kind = tokens.iter().filter(|token| token.kind == kind);
        of_kind.map(|token| token.range.len()).sum()
    };
    println!("{}: {} bytes", language.name, text.len());
    println!("comments: {}", bytes(Kind::Comment));
    println!("strings:  {}", bytes(Kind::String));
    println!("keywords: {}", bytes(Kind::Keyword));
    Ok(())
}
