//! Config file formats: TOML and YAML, each behind its cargo feature. The
//! parsers only turn text into a tree with positions; this module converts
//! that tree into a [`Value`] whose every node knows its file and line.

use std::fmt;
use std::path::Path;
#[cfg(any(feature = "toml", feature = "yaml"))]
use std::path::PathBuf;

use crate::error::Problem;
use crate::value::Value;
#[cfg(any(feature = "toml", feature = "yaml"))]
use crate::value::{Map, Origin, ValueKind};

/// A config file format, chosen by the extension of the file. Both formats
/// give every value its file and line, for errors and the listing.
///
/// ```
/// use sokkel_settings::Format;
///
/// assert_eq!(Format::Toml.to_string(), "TOML");
/// assert_eq!(Format::Yaml.to_string(), "YAML");
/// ```
///
/// A file is refused if the feature of its format is off. The message
/// names the feature. The file is not read as another format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// TOML, for `.toml` files. Needs the `toml` feature.
    Toml,
    /// YAML, for `.yaml` and `.yml` files. Needs the `yaml` feature.
    Yaml,
}

impl Format {
    /// The format that the extension of a path names, if any.
    ///
    /// ```
    /// use sokkel_settings::Format;
    ///
    /// assert_eq!(Format::from_path("app.yml".as_ref()), Some(Format::Yaml));
    /// assert_eq!(Format::from_path("app.json".as_ref()), None);
    /// ```
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "toml" => Some(Self::Toml),
            "yaml" | "yml" => Some(Self::Yaml),
            _ => None,
        }
    }

    fn feature(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::Yaml => "yaml",
        }
    }

    /// Parses a file's text into a value tree.
    pub(crate) fn parse(self, text: &str, path: &Path) -> Result<Value, Problem> {
        match self {
            #[cfg(feature = "toml")]
            Self::Toml => toml_format::parse(text, path),
            #[cfg(feature = "yaml")]
            Self::Yaml => yaml_format::parse(text, path),
            #[allow(unreachable_patterns)]
            _ => {
                let _ = text;
                Err(Problem::FormatDisabled {
                    path: path.to_owned(),
                    feature: self.feature(),
                })
            }
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
        })
    }
}

#[cfg(any(feature = "toml", feature = "yaml"))]
fn origin(path: &Path, line: usize) -> Origin {
    Origin::File {
        path: path.to_owned(),
        line: Some(line),
    }
}

#[cfg(any(feature = "toml", feature = "yaml"))]
fn syntax(path: &Path, line: Option<usize>, message: impl Into<String>) -> Problem {
    Problem::Syntax {
        path: Some(PathBuf::from(path)),
        line,
        message: message.into(),
    }
}

#[cfg(feature = "toml")]
mod toml_format {
    use std::path::Path;

    use toml::Spanned;
    use toml::de::{DeTable, DeValue};

    use super::{Map, Origin, ValueKind, origin, syntax};
    use crate::error::Problem;
    use crate::value::Value;

    /// Byte offsets to 1-based line numbers.
    struct Lines(Vec<usize>);

    impl Lines {
        fn new(text: &str) -> Self {
            let mut starts = vec![0];
            starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
            Self(starts)
        }

        fn line(&self, offset: usize) -> usize {
            self.0.partition_point(|&start| start <= offset)
        }
    }

    pub(super) fn parse(text: &str, path: &Path) -> Result<Value, Problem> {
        let lines = Lines::new(text);
        let table = DeTable::parse(text).map_err(|e| {
            syntax(
                path,
                e.span().map(|span| lines.line(span.start)),
                e.message(),
            )
        })?;
        let root = Origin::File {
            path: path.to_owned(),
            line: None,
        };
        table_value(table.get_ref(), &lines, path, root)
    }

    fn table_value(
        table: &DeTable<'_>,
        lines: &Lines,
        path: &Path,
        at: Origin,
    ) -> Result<Value, Problem> {
        let mut map = Map::new();
        for (key, value) in table {
            // A key's line is where people look; a table's value spans
            // many lines.
            let line = lines.line(key.span().start);
            let converted = convert(value, lines, path, line)?;
            map.insert(key.get_ref().to_string(), converted);
        }
        Ok(Value::new(ValueKind::Map(map), at))
    }

    fn convert(
        value: &Spanned<DeValue<'_>>,
        lines: &Lines,
        path: &Path,
        line: usize,
    ) -> Result<Value, Problem> {
        let at = origin(path, line);
        let kind = match value.get_ref() {
            DeValue::String(s) => ValueKind::String(s.to_string()),
            DeValue::Integer(i) => {
                let digits = i.as_str().replace('_', "");
                let parsed = i64::from_str_radix(&digits, i.radix())
                    .map_err(|_| syntax(path, Some(line), "an integer does not fit in 64 bits"))?;
                ValueKind::Int(parsed)
            }
            DeValue::Float(x) => {
                let text = x.as_str().replace('_', "");
                let parsed = text
                    .parse::<f64>()
                    .map_err(|_| syntax(path, Some(line), "a float that is not a number"))?;
                ValueKind::Float(parsed)
            }
            DeValue::Boolean(b) => ValueKind::Bool(*b),
            DeValue::Datetime(d) => ValueKind::String(d.to_string()),
            DeValue::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in &**items {
                    let item_line = lines.line(item.span().start);
                    out.push(convert(item, lines, path, item_line)?);
                }
                ValueKind::List(out)
            }
            DeValue::Table(table) => return table_value(table, lines, path, at),
        };
        Ok(Value::new(kind, at))
    }
}

#[cfg(feature = "yaml")]
mod yaml_format {
    use std::path::Path;

    use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, ScalarStyle, YamlData};

    use super::{Map, Origin, ValueKind, origin, syntax};
    use crate::error::Problem;
    use crate::value::Value;

    pub(super) fn parse(text: &str, path: &Path) -> Result<Value, Problem> {
        let documents = MarkedYaml::load_from_str(text)
            .map_err(|e| syntax(path, Some(e.marker().line()), e.info()))?;
        let root = Origin::File {
            path: path.to_owned(),
            line: None,
        };
        match documents.as_slice() {
            [] => Ok(Value::map(root)),
            [document] => match &document.data {
                YamlData::Value(Scalar::Null) => Ok(Value::map(root)),
                YamlData::Mapping(_) => {
                    let mut value = convert(document, path)?;
                    value.set_root_origin(root);
                    Ok(value)
                }
                _ => Err(syntax(
                    path,
                    Some(document.span.start.line()),
                    "the document must be a mapping of keys to values",
                )),
            },
            [_, second, ..] => Err(syntax(
                path,
                Some(second.span.start.line()),
                "a settings file holds one YAML document, not several",
            )),
        }
    }

    fn scalar(value: &Scalar<'_>) -> ValueKind {
        match value {
            Scalar::Null => ValueKind::Null,
            Scalar::Boolean(b) => ValueKind::Bool(*b),
            Scalar::Integer(i) => ValueKind::Int(*i),
            Scalar::FloatingPoint(x) => ValueKind::Float(x.into_inner()),
            Scalar::String(s) => ValueKind::String(s.to_string()),
        }
    }

    fn convert(node: &MarkedYaml<'_>, path: &Path) -> Result<Value, Problem> {
        let line = node.span.start.line();
        let kind = match &node.data {
            YamlData::Value(value) => scalar(value),
            YamlData::Representation(text, style, _) => match style {
                ScalarStyle::Plain => scalar(&Scalar::parse_from_cow(text.clone())),
                _ => ValueKind::String(text.to_string()),
            },
            YamlData::Sequence(items) => ValueKind::List(
                items
                    .iter()
                    .map(|item| convert(item, path))
                    .collect::<Result<_, _>>()?,
            ),
            YamlData::Mapping(mapping) => {
                let mut map = Map::new();
                for (key, value) in mapping {
                    let name = match convert(key, path)?.kind() {
                        ValueKind::String(s) => s.clone(),
                        ValueKind::Int(i) => i.to_string(),
                        ValueKind::Bool(b) => b.to_string(),
                        ValueKind::Float(x) => x.to_string(),
                        _ => {
                            return Err(syntax(
                                path,
                                Some(key.span.start.line()),
                                "a key must be a string or a number",
                            ));
                        }
                    };
                    let mut converted = convert(value, path)?;
                    // A value's origin is its key's line, as in TOML.
                    converted.set_root_origin(origin(path, key.span.start.line()));
                    map.insert(name, converted);
                }
                ValueKind::Map(map)
            }
            YamlData::Tagged(_, inner) => return convert(inner, path),
            YamlData::Alias(_) => {
                return Err(syntax(path, Some(line), "an alias whose anchor is unknown"));
            }
            YamlData::BadValue => {
                return Err(syntax(
                    path,
                    Some(line),
                    "a value that does not fit its tag",
                ));
            }
        };
        Ok(Value::new(kind, origin(path, line)))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_extension_picks_the_format() {
        assert_eq!(Format::from_path(Path::new("a/b.TOML")), Some(Format::Toml));
        assert_eq!(Format::from_path(Path::new("b.yaml")), Some(Format::Yaml));
        assert_eq!(Format::from_path(Path::new("b")), None);
    }

    #[cfg(not(feature = "yaml"))]
    #[test]
    fn a_format_whose_feature_is_off_says_so() {
        let problem = Format::Yaml.parse("a: 1", Path::new("a.yaml")).unwrap_err();
        assert!(matches!(
            problem,
            Problem::FormatDisabled {
                feature: "yaml",
                ..
            }
        ));
        assert!(problem.to_string().contains("`yaml` feature"), "{problem}");
    }

    #[cfg(feature = "toml")]
    mod toml {
        #![allow(clippy::unwrap_used, clippy::panic)]

        use super::super::*;
        use crate::value::Origin;

        fn line(value: &Value) -> Option<usize> {
            match value.origin() {
                Origin::File { line, .. } => *line,
                _ => None,
            }
        }

        #[test]
        fn every_value_knows_its_line() {
            let text = "name = \"app\"\nport = 8_080\n\n[database]\nurl = \"pg://\"\npool = 0x10\nratio = 1_0.5\nhosts = [\n  \"a\",\n  \"b\",\n]\nwhen = 1979-05-27\n";
            let value = Format::Toml.parse(text, Path::new("app.toml")).unwrap();
            assert_eq!(line(value.get("name").unwrap()), Some(1));
            assert_eq!(line(value.get("database.url").unwrap()), Some(5));
            assert_eq!(value.get("port").unwrap().kind(), &ValueKind::Int(8080));
            assert_eq!(
                value.get("database.pool").unwrap().kind(),
                &ValueKind::Int(16)
            );
            assert_eq!(
                value.get("database.ratio").unwrap().kind(),
                &ValueKind::Float(10.5)
            );
            assert_eq!(
                value.get("database.when").unwrap().as_str(),
                Some("1979-05-27")
            );
            let ValueKind::List(hosts) = value.get("database.hosts").unwrap().kind() else {
                panic!("hosts is not a list");
            };
            assert_eq!(line(&hosts[1]), Some(10));
        }

        #[test]
        fn a_syntax_error_names_the_line() {
            let problem = Format::Toml
                .parse("a = 1\nb = \n", Path::new("bad.toml"))
                .unwrap_err();
            let Problem::Syntax { line, path, .. } = &problem else {
                panic!("not a syntax problem: {problem}");
            };
            assert_eq!(*line, Some(2));
            assert_eq!(path.as_deref(), Some(Path::new("bad.toml")));
        }
    }

    #[cfg(feature = "yaml")]
    mod yaml {
        #![allow(clippy::unwrap_used, clippy::panic)]

        use super::super::*;
        use crate::value::Origin;

        fn line(value: &Value) -> Option<usize> {
            match value.origin() {
                Origin::File { line, .. } => *line,
                _ => None,
            }
        }

        #[test]
        fn every_value_knows_its_line() {
            let text = "name: app\nport: 8080\ndebug: true\nnothing: ~\nquoted: \"8080\"\ndatabase:\n  url: pg://\n  ratio: 0.5\n  hosts:\n    - a\n    - b\n";
            let value = Format::Yaml.parse(text, Path::new("app.yaml")).unwrap();
            assert_eq!(line(value.get("name").unwrap()), Some(1));
            assert_eq!(line(value.get("database.url").unwrap()), Some(7));
            assert_eq!(line(value.get("database").unwrap()), Some(6));
            assert_eq!(value.get("port").unwrap().kind(), &ValueKind::Int(8080));
            assert_eq!(value.get("debug").unwrap().kind(), &ValueKind::Bool(true));
            assert_eq!(value.get("nothing").unwrap().kind(), &ValueKind::Null);
            assert_eq!(value.get("quoted").unwrap().as_str(), Some("8080"));
            assert_eq!(
                value.get("database.ratio").unwrap().kind(),
                &ValueKind::Float(0.5)
            );
            let ValueKind::List(hosts) = value.get("database.hosts").unwrap().kind() else {
                panic!("hosts is not a list");
            };
            assert_eq!(line(&hosts[1]), Some(11));
        }

        #[test]
        fn anchors_and_aliases_resolve() {
            let text = "base: &base\n  pool: 5\ncopy: *base\n";
            let value = Format::Yaml.parse(text, Path::new("a.yaml")).unwrap();
            assert_eq!(value.get("copy.pool").unwrap().kind(), &ValueKind::Int(5));
        }

        #[test]
        fn an_empty_document_is_an_empty_map() {
            let value = Format::Yaml
                .parse("# nothing\n", Path::new("a.yaml"))
                .unwrap();
            assert_eq!(value.as_map().map(Map::len), Some(0));
        }

        #[test]
        fn a_document_that_is_not_a_mapping_is_refused() {
            let problem = Format::Yaml
                .parse("- a\n- b\n", Path::new("a.yaml"))
                .unwrap_err();
            assert!(
                problem.to_string().contains("must be a mapping"),
                "{problem}"
            );
        }

        #[test]
        fn a_syntax_error_names_the_line() {
            let problem = Format::Yaml
                .parse("a: 1\nb: [1, 2\n", Path::new("bad.yaml"))
                .unwrap_err();
            let Problem::Syntax { line, .. } = &problem else {
                panic!("not a syntax problem: {problem}");
            };
            assert!(line.is_some(), "{problem}");
        }
    }
}
