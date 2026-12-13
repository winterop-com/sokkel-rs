//! Example config files written from a struct's docs and defaults: TOML,
//! YAML, and the variables of a `.env` file.
//!
//! All three say the same: every setting with its doc, the variables that
//! set it, and its default, or a placeholder marked required, optional or
//! secret. Settings are commented out with a bare `#` (`#port = 8080`),
//! explanations with `# `, so a file loads as the defaults do, and removing
//! the `#` before a setting gives the value it shows. The variable names
//! come from the same list the environment source reads.

use std::collections::HashMap;
use std::fmt::Write;

use crate::format::Format;
use crate::schema::{Field, Leaf, Schema};
use crate::value::{Value, ValueKind, key_name, quote};

/// A config file for the schema, in TOML or YAML.
pub(crate) fn file(schema: &Schema, format: Format) -> String {
    let mut writer = match format {
        Format::Yaml => Writer::new(Style::Yaml),
        Format::Toml => Writer::new(Style::Toml),
    };
    writer.write(schema)
}

/// A `.env` file for the schema: every variable, commented out.
pub(crate) fn env(schema: &Schema) -> String {
    Writer::new(Style::Env).write(schema)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Toml,
    Yaml,
    Env,
}

impl Style {
    /// What cannot hold a null, in the note for such a default.
    fn no_null(self) -> &'static str {
        match self {
            Style::Toml => "TOML",
            Style::Yaml => "YAML",
            Style::Env => "a variable",
        }
    }
}

/// What a setting shows: its default, or a placeholder and why.
enum Shown {
    Default(Value),
    Secret,
    Required,
    Optional,
}

struct Writer {
    style: Style,
    out: String,
    /// The settings by path, with the variable names the loader reads.
    /// Keyed by the segments, not their dotted join: a key may contain a
    /// dot, and `a.b` the key must not be taken for `b` nested in `a`.
    leaves: HashMap<Vec<&'static str>, Leaf>,
    /// How many enclosing sections are commented out.
    commented: usize,
}

impl Writer {
    fn new(style: Style) -> Self {
        Self {
            style,
            out: String::new(),
            leaves: HashMap::new(),
            commented: 0,
        }
    }

    fn write(&mut self, schema: &Schema) -> String {
        self.leaves = schema
            .leaves(schema.env_prefix(), schema.nested_delimiter())
            .into_iter()
            .map(|leaf| (leaf.path.clone(), leaf))
            .collect();
        for line in schema.doc().lines() {
            self.note(0, line);
        }
        if !schema.doc().is_empty() {
            self.out.push('\n');
        }
        self.table(schema, &mut Vec::new());
        while self.out.ends_with("\n\n") {
            self.out.pop();
        }
        std::mem::take(&mut self.out)
    }

    /// An explanation: `# text`, or `#` alone for a blank line.
    fn note(&mut self, depth: usize, line: &str) {
        let indent = self.indent(depth);
        if line.is_empty() {
            let _ = writeln!(self.out, "{indent}#");
        } else {
            let _ = writeln!(self.out, "{indent}# {line}");
        }
    }

    /// A line of the file, commented out with a bare `#` when asked or when
    /// inside a commented-out section.
    fn content(&mut self, depth: usize, line: &str, commented: bool) {
        let indent = self.indent(depth);
        let hash = if commented || self.commented > 0 {
            "#"
        } else {
            ""
        };
        let _ = writeln!(self.out, "{indent}{hash}{line}");
    }

    fn indent(&self, depth: usize) -> String {
        match self.style {
            Style::Yaml => "  ".repeat(depth),
            Style::Toml | Style::Env => String::new(),
        }
    }

    fn table(&mut self, schema: &Schema, path: &mut Vec<&'static str>) {
        // Plain settings before nested sections: TOML needs it, and the
        // other formats follow, so the files read alike.
        for field in schema.fields().iter().filter(|f| f.nested().is_none()) {
            self.leaf(field, path);
        }
        for field in schema.fields() {
            let Some(nested) = field.nested() else {
                continue;
            };
            self.section(field, nested, path);
        }
    }

    fn section(&mut self, field: &Field, nested: &Schema, path: &mut Vec<&'static str>) {
        let depth = path.len();
        path.push(field.name());
        for line in field.doc().lines() {
            self.note(depth, line);
        }
        // Even an empty table would stop the struct's own default from
        // applying, so such a section is commented out whole.
        let defaulted = field.may_be_absent();
        if defaulted {
            let note = match self.style {
                Style::Env => "Optional: without any of these, its default applies.",
                Style::Toml | Style::Yaml => "Optional: without this table, its default applies.",
            };
            self.note(depth, note);
        }
        match self.style {
            Style::Toml => {
                let header: Vec<String> = path.iter().map(|p| key_name(p)).collect();
                self.content(depth, &format!("[{}]", header.join(".")), defaulted);
                self.out.push('\n');
            }
            Style::Yaml => {
                self.content(depth, &format!("{}:", yaml_key(field.name())), defaulted);
            }
            Style::Env => {
                self.note(depth, &format!("[{}]", path.join(".")));
                self.out.push('\n');
            }
        }
        if defaulted {
            self.commented += 1;
        }
        self.table(nested, path);
        if defaulted {
            self.commented -= 1;
        }
        path.pop();
    }

    fn leaf(&mut self, field: &Field, path: &[&'static str]) {
        let depth = match self.style {
            Style::Yaml => path.len(),
            Style::Toml | Style::Env => 0,
        };
        let mut key_path = path.to_vec();
        key_path.push(field.name());
        let (env, secret) = self.leaves.get(&key_path).map_or_else(
            || (Vec::new(), field.is_secret()),
            |l| (l.env.clone(), l.secret),
        );

        for line in field.doc().lines() {
            self.note(depth, line);
        }
        match self.style {
            Style::Env => {
                if env.len() > 1 {
                    self.note(depth, &format!("Also read: {}", env[1..].join(", ")));
                }
            }
            Style::Toml | Style::Yaml => {
                if !env.is_empty() {
                    self.note(depth, &format!("Environment: {}", env.join(", ")));
                }
            }
        }

        let default = field.default_value().and_then(Result::ok);
        let shown = match default {
            _ if secret => Shown::Secret,
            Some(value) if !matches!(value.kind(), ValueKind::Null) => Shown::Default(value),
            _ if field.may_be_absent() => Shown::Optional,
            _ => Shown::Required,
        };
        let name = match self.style {
            Style::Toml => key_name(field.name()),
            Style::Yaml => yaml_key(field.name()),
            Style::Env => env.first().cloned().unwrap_or_default(),
        };
        let placeholder = self.placeholder(field.ty());
        let text = match shown {
            Shown::Default(value) => {
                if let Some(text) = self.value(&value) {
                    text
                } else {
                    let note = format!(
                        "Its default, {value}, holds a null, which {} cannot write.",
                        self.style.no_null()
                    );
                    self.note(depth, &note);
                    placeholder.to_owned()
                }
            }
            Shown::Secret => {
                self.note(
                    depth,
                    "Secret: better set through the environment or a secrets directory.",
                );
                placeholder.to_owned()
            }
            Shown::Required => {
                self.note(depth, "Required.");
                placeholder.to_owned()
            }
            Shown::Optional => {
                self.note(depth, "Optional.");
                placeholder.to_owned()
            }
        };
        let line = self.assignment(&name, &text);
        self.content(depth, &line, true);
        self.out.push('\n');
    }

    fn assignment(&self, name: &str, value: &str) -> String {
        match self.style {
            Style::Toml => format!("{name} = {value}"),
            Style::Yaml => format!("{name}: {value}"),
            Style::Env => format!("{name}={value}"),
        }
    }

    /// A default as the format writes it, or `None` when it holds a null
    /// the format cannot write.
    fn value(&self, value: &Value) -> Option<String> {
        match self.style {
            Style::Toml => no_null(value).then(|| value.to_string()),
            Style::Yaml => Some(yaml_value(value)),
            Style::Env => no_null(value).then(|| env_value(value)),
        }
    }

    fn placeholder(&self, ty: &str) -> &'static str {
        match self.style {
            Style::Env => "",
            Style::Toml | Style::Yaml => placeholder(ty),
        }
    }
}

/// Whether a value has no null, at any depth.
fn no_null(value: &Value) -> bool {
    match value.kind() {
        ValueKind::Null => false,
        ValueKind::List(items) => items.iter().all(no_null),
        ValueKind::Map(map) => map.values().all(no_null),
        _ => true,
    }
}

/// A YAML key: plain when YAML surely reads it back as the same string,
/// quoted otherwise. A plain key starts with a letter or `_`, so no number
/// in any notation (`0xFF`, `0o10`, `1e3`) is left plain.
fn yaml_key(key: &str) -> String {
    let plain = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !matches!(
            key.to_ascii_lowercase().as_str(),
            "null" | "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n"
        );
    if plain { key.to_owned() } else { quote(key) }
}

/// A value in YAML's flow syntax. Strings are always quoted, so YAML does
/// not read them as numbers or booleans.
fn yaml_value(value: &Value) -> String {
    match value.kind() {
        ValueKind::Null => "null".into(),
        ValueKind::Bool(b) => b.to_string(),
        ValueKind::Int(i) => i.to_string(),
        ValueKind::Float(x) if x.is_nan() => ".nan".into(),
        ValueKind::Float(x) if x.is_infinite() => {
            if *x > 0.0 {
                ".inf".into()
            } else {
                "-.inf".into()
            }
        }
        ValueKind::Float(_) | ValueKind::String(_) => value.to_string(),
        ValueKind::List(items) => {
            let items: Vec<String> = items.iter().map(yaml_value).collect();
            format!("[{}]", items.join(", "))
        }
        ValueKind::Map(map) => {
            let entries: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", yaml_key(k), yaml_value(v)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}

/// A value as a `.env` file writes it: the text a variable would hold,
/// quoted when the parser would otherwise change it.
fn env_value(value: &Value) -> String {
    let text = match value.kind() {
        ValueKind::String(s) => s.clone(),
        _ => value.to_string(),
    };
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@+,=%".contains(c));
    if plain {
        text
    } else if !text.contains(['\'', '\n', '\r']) {
        format!("'{text}'")
    } else {
        let mut out = String::from("\"");
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '$' => out.push_str("\\$"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
}

/// An example value for a type with no default.
fn placeholder(ty: &str) -> &'static str {
    let inner = ty
        .strip_prefix("Option<")
        .or_else(|| ty.strip_prefix("Secret<"))
        .unwrap_or(ty);
    let inner = inner
        .strip_prefix("Secret<")
        .or_else(|| inner.strip_prefix("Option<"))
        .unwrap_or(inner);
    let head = inner
        .split('<')
        .next()
        .unwrap_or(inner)
        .rsplit("::")
        .next()
        .unwrap_or(inner);
    match head.trim_end_matches('>') {
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "isize" => "0",
        "f32" | "f64" => "0.0",
        "bool" => "false",
        "Vec" | "VecDeque" | "HashSet" | "BTreeSet" => "[]",
        "HashMap" | "BTreeMap" => "{}",
        _ => "\"\"",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{env_value, placeholder, yaml_key, yaml_value};
    use crate::value::{Origin, Value};

    fn v<T: serde::Serialize>(value: &T) -> Value {
        Value::from_serialize(value, &Origin::Default).unwrap()
    }

    #[test]
    fn placeholders_fit_the_type() {
        assert_eq!(placeholder("u16"), "0");
        assert_eq!(placeholder("Option<Secret<String>>"), "\"\"");
        assert_eq!(placeholder("Vec<String>"), "[]");
        assert_eq!(placeholder("std::collections::HashMap<String, u8>"), "{}");
        assert_eq!(placeholder("Option<f64>"), "0.0");
        assert_eq!(placeholder("std::path::PathBuf"), "\"\"");
    }

    #[test]
    fn yaml_keys_are_quoted_when_yaml_would_read_them_otherwise() {
        assert_eq!(yaml_key("port"), "port");
        assert_eq!(yaml_key("max-connections"), "max-connections");
        assert_eq!(yaml_key("null"), "\"null\"");
        assert_eq!(yaml_key("On"), "\"On\"");
        assert_eq!(yaml_key("80"), "\"80\"");
        assert_eq!(yaml_key("0xFF"), "\"0xFF\"");
        assert_eq!(yaml_key("0o10"), "\"0o10\"");
        assert_eq!(yaml_key("-1"), "\"-1\"");
        assert_eq!(yaml_key("_private"), "_private");
        assert_eq!(yaml_key("a b"), "\"a b\"");
    }

    #[test]
    fn yaml_values_use_flow_syntax() {
        assert_eq!(yaml_value(&v(&"8080")), "\"8080\"");
        assert_eq!(yaml_value(&v(&1.0)), "1.0");
        assert_eq!(yaml_value(&v(&f64::INFINITY)), ".inf");
        assert_eq!(yaml_value(&v(&vec![Some(1), None])), "[1, null]");
        let map = std::collections::BTreeMap::from([("a b", 1), ("c", 2)]);
        assert_eq!(yaml_value(&v(&map)), "{\"a b\": 1, c: 2}");
    }

    #[test]
    fn env_values_are_quoted_only_when_needed() {
        assert_eq!(
            env_value(&v(&"postgres://db:5432/app")),
            "postgres://db:5432/app"
        );
        assert_eq!(env_value(&v(&8080)), "8080");
        assert_eq!(env_value(&v(&"")), "''");
        assert_eq!(env_value(&v(&"two words")), "'two words'");
        assert_eq!(env_value(&v(&vec!["en", "nb"])), "'[\"en\", \"nb\"]'");
        assert_eq!(env_value(&v(&"it's\n$HOME")), "\"it's\\n\\$HOME\"");
    }
}
