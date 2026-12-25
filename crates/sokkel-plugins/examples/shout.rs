//! A plugin in a session, which says things louder. Type a line to it:
//!
//! ```text
//! cargo run -p sokkel-plugins --example shout
//! {"id":1,"method":"shout","params":{"words":"hello"}}
//! ```

use serde_json::json;

fn main() -> std::io::Result<()> {
    sokkel_plugins::serve(|request, _asked| match request.method.as_str() {
        "shout" => {
            let words = request.params["words"]
                .as_str()
                .ok_or("shout takes words")?;
            Ok(json!(words.to_uppercase()))
        }
        other => Err(format!("there is no {other}")),
    })
}
