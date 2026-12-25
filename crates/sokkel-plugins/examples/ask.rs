//! Lists the plugins in the folder that apps share, or enables one and asks it something:
//!
//! ```text
//! cargo run -p sokkel-plugins --example ask
//! cargo run -p sokkel-plugins --example ask -- hello Ada
//! ```

use std::error::Error;

use sokkel_plugins::{Cancel, Plugins, Settings, common_folder, in_folders};

fn main() -> Result<(), Box<dyn Error>> {
    let home = std::env::home_dir().ok_or("there is no home folder")?;
    let plugins = Plugins::new(in_folders([common_folder(&home)]), Settings::default());
    let mut args = std::env::args().skip(1);
    let Some(id) = args.next() else {
        for found in plugins.found() {
            match &found.manifest {
                Some(Ok(manifest)) => println!("{}: {}", found.id, manifest.description),
                Some(Err(why)) => println!("{}: {why}", found.id),
                None => println!("{}", found.id),
            }
        }
        return Ok(());
    };
    plugins.enable(&id)?;
    let words = args.collect::<Vec<_>>().join(" ");
    println!("{}", plugins.ask(&id, &words, &Cancel::new())?.value);
    Ok(())
}
