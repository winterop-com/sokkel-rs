//! A serde `Deserializer` over the value tree.
//!
//! Every error it returns carries the key path of the value that failed and
//! that value's [`Origin`], so a message can say `port` came from
//! `APP_PORT` or from line 3 of a file.
//!
//! It converts leniently where text is all a source can hold: a string
//! becomes a number, a boolean, a list or a map when the target type asks for
//! one. Other mismatches, such as a number where a string is wanted, are
//! errors.

use std::fmt;

use serde::de::{
    self, DeserializeSeed, Deserializer, EnumAccess, IntoDeserializer, MapAccess, SeqAccess,
    Unexpected, VariantAccess, Visitor,
};

use crate::inline;
use crate::value::{Origin, Value, ValueKind, join_path};

/// A deserialization error, with where it happened once known.
#[derive(Debug, Clone, PartialEq)]
pub struct DeError {
    pub(crate) kind: DeErrorKind,
    /// The key path, set by the innermost value the error passed through.
    pub(crate) path: Option<Vec<String>>,
    /// The origin of the value at `path`, boxed to keep errors small.
    pub(crate) origin: Option<Box<Origin>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DeErrorKind {
    Message {
        /// The full message, which may quote the value.
        text: String,
        /// The same without the value, for secrets; `None` when the
        /// message came from elsewhere and its shape is unknown.
        hidden: Option<String>,
    },
    /// A required field is absent: its name, under `path`.
    Missing(String),
}

impl DeError {
    pub(crate) fn missing_at(path: &[&str]) -> Self {
        let (field, parent) = path.split_last().map_or(("", &[][..]), |(f, p)| (*f, p));
        Self {
            kind: DeErrorKind::Missing(field.to_owned()),
            path: Some(parent.iter().map(|s| (*s).to_owned()).collect()),
            origin: None,
        }
    }

    /// The full key path, with a missing field's name appended.
    pub(crate) fn key(&self) -> String {
        let mut path = self.path.clone().unwrap_or_default();
        if let DeErrorKind::Missing(field) = &self.kind {
            path.push(field.clone());
        }
        join_path(&path)
    }

    /// The message without the key or origin.
    pub(crate) fn message(&self) -> String {
        match &self.kind {
            DeErrorKind::Message { text, .. } => text.clone(),
            DeErrorKind::Missing(_) => "missing".into(),
        }
    }

    /// The message with no part of the value in it, for a secret.
    pub(crate) fn hidden_message(&self) -> String {
        match &self.kind {
            DeErrorKind::Message {
                hidden: Some(hidden),
                ..
            } => hidden.clone(),
            DeErrorKind::Message { hidden: None, .. } => {
                "invalid value (details hidden: the setting is secret)".into()
            }
            DeErrorKind::Missing(_) => "missing".into(),
        }
    }

    fn with_hidden(text: String, hidden: String) -> Self {
        Self {
            kind: DeErrorKind::Message {
                text,
                hidden: Some(hidden),
            },
            path: None,
            origin: None,
        }
    }

    pub(crate) fn is_missing(&self) -> bool {
        matches!(self.kind, DeErrorKind::Missing(_))
    }
}

impl fmt::Display for DeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = self.key();
        if key.is_empty() {
            f.write_str(&self.message())?;
        } else {
            write!(f, "{key}: {}", self.message())?;
        }
        if let Some(origin) = &self.origin {
            write!(f, " ({origin})")?;
        }
        Ok(())
    }
}

impl std::error::Error for DeError {}

impl de::Error for DeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self {
            kind: DeErrorKind::Message {
                text: msg.to_string(),
                hidden: None,
            },
            path: None,
            origin: None,
        }
    }

    fn invalid_type(unexpected: Unexpected<'_>, expected: &dyn de::Expected) -> Self {
        Self::with_hidden(
            format!("invalid type: {unexpected}, expected {expected}"),
            format!(
                "invalid type: {}, expected {expected}",
                kind_of(&unexpected)
            ),
        )
    }

    fn invalid_value(unexpected: Unexpected<'_>, expected: &dyn de::Expected) -> Self {
        Self::with_hidden(
            format!("invalid value: {unexpected}, expected {expected}"),
            format!(
                "invalid value: {}, expected {expected}",
                kind_of(&unexpected)
            ),
        )
    }

    fn invalid_length(len: usize, expected: &dyn de::Expected) -> Self {
        let text = format!("invalid length {len}, expected {expected}");
        Self::with_hidden(text.clone(), text)
    }

    fn unknown_variant(variant: &str, expected: &'static [&'static str]) -> Self {
        Self::with_hidden(
            format!("unknown variant `{variant}`, expected {}", one_of(expected)),
            format!("unknown variant, expected {}", one_of(expected)),
        )
    }

    fn unknown_field(field: &str, expected: &'static [&'static str]) -> Self {
        if expected.is_empty() {
            Self::with_hidden(
                format!("unknown field `{field}`, there are no fields"),
                "an unknown field, there are no fields".into(),
            )
        } else {
            Self::with_hidden(
                format!("unknown field `{field}`, expected {}", one_of(expected)),
                format!("an unknown field, expected {}", one_of(expected)),
            )
        }
    }

    fn missing_field(field: &'static str) -> Self {
        Self {
            kind: DeErrorKind::Missing(field.to_owned()),
            path: None,
            origin: None,
        }
    }
}

type Result<T> = std::result::Result<T, DeError>;

/// Deserializes from one node of the tree, knowing its key path.
pub(crate) struct ValueDe<'a> {
    value: &'a Value,
    path: Vec<String>,
}

impl<'a> ValueDe<'a> {
    pub(crate) fn new<S: AsRef<str>>(value: &'a Value, path: &[S]) -> Self {
        Self {
            value,
            path: path.iter().map(|s| s.as_ref().to_owned()).collect(),
        }
    }

    fn child(&self, segment: String, value: &'a Value) -> ValueDe<'a> {
        let mut path = self.path.clone();
        path.push(segment);
        ValueDe { value, path }
    }

    /// Stamps this node's path and origin on an error that has none yet.
    fn locate(&self, mut error: DeError) -> DeError {
        if error.path.is_none() {
            error.path = Some(self.path.clone());
            if !error.is_missing() {
                error.origin = Some(Box::new(self.value.origin().clone()));
            }
        }
        error
    }

    fn unexpected(&self) -> Unexpected<'a> {
        match self.value.kind() {
            ValueKind::Null => Unexpected::Unit,
            ValueKind::Bool(b) => Unexpected::Bool(*b),
            ValueKind::Int(i) => Unexpected::Signed(*i),
            ValueKind::Float(x) => Unexpected::Float(*x),
            ValueKind::String(s) => Unexpected::Str(s),
            ValueKind::List(_) => Unexpected::Seq,
            ValueKind::Map(_) => Unexpected::Map,
        }
    }

    fn any<'de, V: Visitor<'de>>(&self, visitor: V) -> Result<V::Value> {
        match self.value.kind() {
            ValueKind::Null => visitor.visit_unit(),
            ValueKind::Bool(b) => visitor.visit_bool(*b),
            ValueKind::Int(i) => visitor.visit_i64(*i),
            ValueKind::Float(x) => visitor.visit_f64(*x),
            ValueKind::String(s) => visitor.visit_str(s),
            ValueKind::List(items) => {
                let mut seq = SeqDe {
                    parent: self,
                    items: items.iter().enumerate(),
                    len: items.len(),
                };
                let value = visitor.visit_seq(&mut seq)?;
                seq.finish()?;
                Ok(value)
            }
            ValueKind::Map(map) => visitor.visit_map(MapDe {
                parent: self,
                entries: map.iter(),
                pending: None,
            }),
        }
    }

    fn integer<'de, V: Visitor<'de>>(&self, visitor: V) -> Result<V::Value> {
        match self.value.kind() {
            ValueKind::String(s) => {
                let text = s.trim().replace('_', "");
                if let Ok(i) = text.parse::<i64>() {
                    visitor.visit_i64(i)
                } else if let Ok(u) = text.parse::<u64>() {
                    visitor.visit_u64(u)
                } else {
                    // Past 64 bits, for i128 and u128. A narrower type
                    // refuses it with the same message as any bad text.
                    let expected = ExpectedOf(&visitor).to_string();
                    let refused = |_: DeError| {
                        de::Error::invalid_value(self.unexpected(), &expected.as_str())
                    };
                    if let Ok(i) = text.parse::<i128>() {
                        visitor.visit_i128(i).map_err(refused)
                    } else if let Ok(u) = text.parse::<u128>() {
                        visitor.visit_u128(u).map_err(refused)
                    } else {
                        Err(de::Error::invalid_value(self.unexpected(), &visitor))
                    }
                }
            }
            _ => self.any(visitor),
        }
    }

    fn float<'de, V: Visitor<'de>>(&self, visitor: V) -> Result<V::Value> {
        match self.value.kind() {
            ValueKind::String(s) => match s.trim().replace('_', "").parse::<f64>() {
                Ok(x) => visitor.visit_f64(x),
                Err(_) => Err(de::Error::invalid_value(self.unexpected(), &visitor)),
            },
            ValueKind::Int(i) => visitor.visit_i64(*i),
            _ => self.any(visitor),
        }
    }

    /// Deserializes from a tree parsed out of this node's string.
    fn parsed<'de, V: Visitor<'de>>(
        &self,
        parsed: std::result::Result<Value, String>,
        visitor: V,
    ) -> Result<V::Value> {
        let value = parsed.map_err(|message| {
            DeError::with_hidden(
                format!(
                    "cannot read {} as {}: {message}",
                    self.unexpected(),
                    ExpectedOf(&visitor)
                ),
                format!(
                    "cannot read {} as {}",
                    kind_of(&self.unexpected()),
                    ExpectedOf(&visitor)
                ),
            )
        })?;
        let inner = ValueDe {
            value: &value,
            path: self.path.clone(),
        };
        inner.any(visitor).map_err(|e| inner.locate(e))
    }
}

/// What kind of value was found, without the value.
fn kind_of(unexpected: &Unexpected<'_>) -> &'static str {
    match unexpected {
        Unexpected::Bool(_) => "a boolean",
        Unexpected::Unsigned(_) | Unexpected::Signed(_) => "an integer",
        Unexpected::Float(_) => "a float",
        Unexpected::Char(_) => "a character",
        Unexpected::Str(_) => "a string",
        Unexpected::Bytes(_) => "bytes",
        Unexpected::Unit => "null",
        Unexpected::Option => "an optional value",
        Unexpected::NewtypeStruct => "a newtype struct",
        Unexpected::Seq => "a list",
        Unexpected::Map => "a map",
        Unexpected::Enum => "an enum",
        Unexpected::UnitVariant
        | Unexpected::NewtypeVariant
        | Unexpected::TupleVariant
        | Unexpected::StructVariant => "an enum variant",
        Unexpected::Other(_) => "a value",
    }
}

/// `` `a` `` or `` one of `a`, `b` ``, as serde words it.
fn one_of(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.as_slice() {
        [] => "nothing".into(),
        [one] => one.clone(),
        [first, second] => format!("{first} or {second}"),
        many => format!("one of {}", many.join(", ")),
    }
}

/// Displays what a visitor expects.
struct ExpectedOf<'v, V>(&'v V);

impl<'de, V: Visitor<'de>> fmt::Display for ExpectedOf<'_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(f)
    }
}

/// Parses the words people write for true and false.
fn boolean(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

macro_rules! integers {
    ($($method:ident),*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            self.integer(visitor).map_err(|e| self.locate(e))
        }
    )*};
}

impl<'de> Deserializer<'de> for ValueDe<'_> {
    type Error = DeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.any(visitor).map_err(|e| self.locate(e))
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let result = match self.value.kind() {
            ValueKind::String(s) => match boolean(s) {
                Some(b) => visitor.visit_bool(b),
                None => Err(de::Error::invalid_value(self.unexpected(), &visitor)),
            },
            ValueKind::Int(0) => visitor.visit_bool(false),
            ValueKind::Int(1) => visitor.visit_bool(true),
            _ => self.any(visitor),
        };
        result.map_err(|e| self.locate(e))
    }

    integers!(
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128
    );

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.float(visitor).map_err(|e| self.locate(e))
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.float(visitor).map_err(|e| self.locate(e))
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let result = match self.value.kind() {
            ValueKind::String(s) => visitor.visit_bytes(s.as_bytes()),
            _ => self.any(visitor),
        };
        result.map_err(|e| self.locate(e))
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let result = match self.value.kind() {
            ValueKind::Null => visitor.visit_none(),
            _ => visitor.visit_some(ValueDe {
                value: self.value,
                path: self.path.clone(),
            }),
        };
        result.map_err(|e| self.locate(e))
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        let path = self.path.clone();
        let value = self.value;
        visitor
            .visit_newtype_struct(ValueDe { value, path })
            .map_err(|e| self.locate(e))
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let result = match self.value.kind() {
            ValueKind::String(s) => {
                let parsed = inline::list(s, self.value.origin());
                self.parsed(parsed, visitor)
            }
            _ => self.any(visitor),
        };
        result.map_err(|e| self.locate(e))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let result = match self.value.kind() {
            ValueKind::String(s) if s.trim_start().starts_with('{') => {
                let parsed = inline::map(s, self.value.origin());
                self.parsed(parsed, visitor)
            }
            _ => self.any(visitor),
        };
        result.map_err(|e| self.locate(e))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        if matches!(self.value.kind(), ValueKind::Null) {
            // A section with nothing in it, as YAML reads `database:` whose
            // keys are all commented out: a struct with no fields set.
            let result = visitor.visit_map(MapDe {
                parent: &self,
                entries: std::iter::empty(),
                pending: None,
            });
            return result.map_err(|e| self.locate(e));
        }
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        let result = match self.value.kind() {
            // A variant with data, written inline as a variable would:
            // `{ Custom = 3 }`.
            ValueKind::String(s) if s.trim_start().starts_with('{') => {
                match inline::map(s, self.value.origin()) {
                    Ok(value) => {
                        let inner = ValueDe {
                            value: &value,
                            path: self.path.clone(),
                        };
                        return inner.deserialize_enum(name, variants, visitor);
                    }
                    Err(message) => self.parsed(Err(message), visitor),
                }
            }
            ValueKind::String(s) => {
                visitor.visit_enum(IntoDeserializer::<DeError>::into_deserializer(s.trim()))
            }
            ValueKind::Map(map) if map.len() == 1 => match map.iter().next() {
                Some((variant, value)) => visitor.visit_enum(EnumDe {
                    variant,
                    value: self.child(variant.clone(), value),
                }),
                None => Err(de::Error::invalid_type(self.unexpected(), &visitor)),
            },
            _ => Err(de::Error::invalid_type(self.unexpected(), &visitor)),
        };
        result.map_err(|e| self.locate(e))
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_any(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

struct SeqDe<'p, 'a, I> {
    parent: &'p ValueDe<'a>,
    items: I,
    len: usize,
}

impl<'a, I: Iterator<Item = (usize, &'a Value)>> SeqDe<'_, 'a, I> {
    /// Fails when the visitor stopped before the end of the list.
    fn finish(&mut self) -> Result<()> {
        let left = self.items.by_ref().count();
        if left == 0 {
            Ok(())
        } else {
            Err(de::Error::invalid_length(
                self.len,
                &format!("{} items", self.len - left).as_str(),
            ))
        }
    }
}

impl<'de, 'a, I: Iterator<Item = (usize, &'a Value)>> SeqAccess<'de> for &mut SeqDe<'_, 'a, I> {
    type Error = DeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        match self.items.next() {
            Some((index, value)) => {
                let child = self.parent.child(format!("[{index}]"), value);
                seed.deserialize(ValueDe {
                    value: child.value,
                    path: child.path.clone(),
                })
                .map(Some)
                .map_err(|e| child.locate(e))
            }
            None => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.len)
    }
}

struct MapDe<'p, 'a, I> {
    parent: &'p ValueDe<'a>,
    entries: I,
    pending: Option<(&'a String, &'a Value)>,
}

impl<'de, 'a, I: Iterator<Item = (&'a String, &'a Value)>> MapAccess<'de> for MapDe<'_, 'a, I> {
    type Error = DeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.pending = Some((key, value));
        // The key goes through the same lenient path as values, so maps
        // keyed by numbers work.
        let key_value = Value::string(key.clone(), value.origin().clone());
        let key_de = self.parent.child(key.clone(), &key_value);
        seed.deserialize(ValueDe {
            value: &key_value,
            path: key_de.path.clone(),
        })
        .map(Some)
        .map_err(|e| key_de.locate(e))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let Some((key, value)) = self.pending.take() else {
            return Err(de::Error::custom(
                "a map value was asked for before its key",
            ));
        };
        let child = self.parent.child(key.clone(), value);
        seed.deserialize(ValueDe {
            value: child.value,
            path: child.path.clone(),
        })
        .map_err(|e| child.locate(e))
    }
}

struct EnumDe<'a> {
    variant: &'a str,
    value: ValueDe<'a>,
}

impl<'de, 'a> EnumAccess<'de> for EnumDe<'a> {
    type Error = DeError;
    type Variant = ValueDe<'a>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, ValueDe<'a>)> {
        let variant =
            seed.deserialize(IntoDeserializer::<DeError>::into_deserializer(self.variant))?;
        Ok((variant, self.value))
    }
}

impl<'de> VariantAccess<'de> for ValueDe<'_> {
    type Error = DeError;

    fn unit_variant(self) -> Result<()> {
        match self.value.kind() {
            ValueKind::Null => Ok(()),
            _ => Err(self.locate(de::Error::invalid_type(
                self.unexpected(),
                &"a variant without data",
            ))),
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_map(visitor)
    }
}

/// Stands in for a field no source supplied: `Option` fields become `None`,
/// anything else is an error, as serde's derive does for a missing field.
pub(crate) struct Missing;

impl<'de> Deserializer<'de> for Missing {
    type Error = DeError;

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value> {
        Err(de::Error::custom("missing"))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_none()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct enum
        identifier ignored_any
    }
}

/// Deserializes a `T` from a tree, with errors that name the key and origin.
pub(crate) fn from_tree<T: de::DeserializeOwned>(value: &Value) -> Result<T> {
    let de = ValueDe::new::<&str>(value, &[]);
    T::deserialize(ValueDe::new::<&str>(value, &[])).map_err(|e| de.locate(e))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, clippy::items_after_statements)]

    use std::collections::{BTreeMap, HashMap};
    use std::path::PathBuf;

    use serde::Deserialize;

    use super::*;
    use crate::value::Map;

    fn env(var: &str) -> Origin {
        Origin::Env { var: var.into() }
    }

    fn file(line: usize) -> Origin {
        Origin::File {
            path: PathBuf::from("app.toml"),
            line: Some(line),
        }
    }

    fn tree(entries: &[(&str, Value)]) -> Value {
        let mut root = Value::map(Origin::Default);
        for (key, value) in entries {
            root.insert(key, value.clone());
        }
        root
    }

    fn s(text: &str, origin: Origin) -> Value {
        Value::string(text, origin)
    }

    fn int(i: i64) -> Value {
        Value::new(ValueKind::Int(i), file(1))
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Server {
        port: u16,
        host: String,
        debug: bool,
        ratio: f64,
        workers: Option<u8>,
    }

    #[test]
    fn variants_with_data_read_from_inline_maps() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        enum Mode {
            Off,
            Custom(u8),
            Range { low: u8, high: u8 },
        }
        let text = |s: &str| Value::string(s, env("APP_MODE"));
        assert_eq!(from_tree::<Mode>(&text("Off")).ok(), Some(Mode::Off));
        assert_eq!(
            from_tree::<Mode>(&text("{ Custom = 3 }")).ok(),
            Some(Mode::Custom(3))
        );
        assert_eq!(
            from_tree::<Mode>(&text("{ Range = { low = 1, high = 9 } }")).ok(),
            Some(Mode::Range { low: 1, high: 9 })
        );
        let error = from_tree::<Mode>(&text("{ Custom = x }")).unwrap_err();
        assert_eq!(error.origin.as_deref(), Some(&env("APP_MODE")));
    }

    #[test]
    fn reads_integers_past_64_bits() {
        let big = Value::string("18446744073709551616", env("APP_BIG"));
        assert_eq!(
            from_tree::<i128>(&big).ok(),
            Some(18_446_744_073_709_551_616)
        );
        assert_eq!(
            from_tree::<u128>(&big).ok(),
            Some(18_446_744_073_709_551_616)
        );
        let negative = Value::string("-9223372036854775809", env("APP_BIG"));
        assert_eq!(
            from_tree::<i128>(&negative).ok(),
            Some(-9_223_372_036_854_775_809)
        );
        let error = from_tree::<u16>(&big).unwrap_err();
        assert_eq!(
            error.message(),
            "invalid value: string \"18446744073709551616\", expected u16"
        );
        assert_eq!(
            error.hidden_message(),
            "invalid value: a string, expected u16"
        );
    }

    #[test]
    fn strings_from_the_environment_become_numbers_and_booleans() {
        let root = tree(&[
            ("port", s("8080", env("APP_PORT"))),
            ("host", s("localhost", env("APP_HOST"))),
            ("debug", s("yes", env("APP_DEBUG"))),
            ("ratio", s("0.25", env("APP_RATIO"))),
            ("workers", s("4", env("APP_WORKERS"))),
        ]);
        let server: Server = from_tree(&root).unwrap();
        assert_eq!(
            server,
            Server {
                port: 8080,
                host: "localhost".into(),
                debug: true,
                ratio: 0.25,
                workers: Some(4),
            }
        );
    }

    #[test]
    fn typed_values_from_files_deserialize_directly() {
        let root = tree(&[
            ("port", int(80)),
            ("host", s("h", file(2))),
            ("debug", Value::new(ValueKind::Bool(false), file(3))),
            ("ratio", int(2)),
            ("workers", Value::new(ValueKind::Null, file(5))),
        ]);
        let server: Server = from_tree(&root).unwrap();
        assert_eq!(server.ratio, 2.0);
        assert_eq!(server.workers, None);
    }

    #[test]
    fn a_bad_value_names_its_key_and_origin() {
        let root = tree(&[
            ("port", s("eighty", env("APP_PORT"))),
            ("host", s("h", file(2))),
            ("debug", s("true", env("APP_DEBUG"))),
            ("ratio", int(1)),
        ]);
        let error = from_tree::<Server>(&root).unwrap_err();
        assert_eq!(error.key(), "port");
        assert_eq!(error.origin.as_deref(), Some(&env("APP_PORT")));
        assert!(error.message().contains("\"eighty\""), "{error}");
        assert!(error.message().contains("u16"), "{error}");
    }

    #[test]
    fn an_out_of_range_number_is_an_error_at_its_key() {
        let root = tree(&[("port", int(70_000))]);
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Port {
            port: u16,
        }
        let error = from_tree::<Port>(&root).unwrap_err();
        assert_eq!(error.key(), "port");
        assert_eq!(error.origin.as_deref(), Some(&file(1)));
        assert!(error.message().contains("70000"), "{error}");
    }

    #[test]
    fn a_number_is_not_taken_for_a_string() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Name {
            name: String,
        }
        let error = from_tree::<Name>(&tree(&[("name", int(5))])).unwrap_err();
        assert!(error.message().contains("expected a string"), "{error}");
    }

    #[test]
    fn a_missing_field_is_reported_by_its_full_key() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Db {
            url: String,
        }
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            database: Db,
        }
        let root = tree(&[("database.pool", int(1))]);
        let error = from_tree::<Root>(&root).unwrap_err();
        assert!(error.is_missing());
        assert_eq!(error.key(), "database.url");
        assert_eq!(error.origin.as_deref(), None);
    }

    #[test]
    fn errors_deep_in_lists_and_maps_carry_the_whole_path() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Upstream {
            weight: u8,
        }
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            upstreams: Vec<Upstream>,
        }
        let mut good = Map::new();
        good.insert("weight".into(), int(1));
        let mut bad = Map::new();
        bad.insert("weight".into(), s("heavy", file(9)));
        let list = Value::new(
            ValueKind::List(vec![
                Value::new(ValueKind::Map(good), file(7)),
                Value::new(ValueKind::Map(bad), file(8)),
            ]),
            file(6),
        );
        let error = from_tree::<Root>(&tree(&[("upstreams", list)])).unwrap_err();
        assert_eq!(error.key(), "upstreams[1].weight");
        assert_eq!(error.origin.as_deref(), Some(&file(9)));
    }

    #[test]
    fn lists_and_maps_can_be_written_in_one_string() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct Root {
            hosts: Vec<String>,
            ports: Vec<u16>,
            weights: BTreeMap<String, u8>,
            pair: (u8, bool),
        }
        let root = tree(&[
            ("hosts", s("a.example, b.example", env("APP_HOSTS"))),
            ("ports", s("[80, 443]", env("APP_PORTS"))),
            ("weights", s("{ a = 1, b: 2 }", env("APP_WEIGHTS"))),
            ("pair", s("[3, on]", env("APP_PAIR"))),
        ]);
        let parsed: Root = from_tree(&root).unwrap();
        assert_eq!(parsed.hosts, ["a.example", "b.example"]);
        assert_eq!(parsed.ports, [80, 443]);
        assert_eq!(parsed.weights["b"], 2);
        assert_eq!(parsed.pair, (3, true));
    }

    #[test]
    fn an_element_parsed_from_a_string_keeps_the_variable_as_origin() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            ports: Vec<u16>,
        }
        let root = tree(&[("ports", s("[80, http]", env("APP_PORTS")))]);
        let error = from_tree::<Root>(&root).unwrap_err();
        assert_eq!(error.key(), "ports[1]");
        assert_eq!(error.origin.as_deref(), Some(&env("APP_PORTS")));
    }

    #[test]
    fn a_malformed_inline_list_says_so() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            ports: Vec<u16>,
        }
        let root = tree(&[("ports", s("[80, 443", env("APP_PORTS")))]);
        let error = from_tree::<Root>(&root).unwrap_err();
        assert_eq!(error.key(), "ports");
        assert!(error.message().starts_with("cannot read"), "{error}");
    }

    #[test]
    fn maps_with_number_keys_deserialize() {
        let mut map = Map::new();
        map.insert("10".into(), s("ten", file(1)));
        let root = tree(&[("names", Value::new(ValueKind::Map(map), file(1)))]);
        #[derive(Debug, Deserialize)]
        struct Root {
            names: HashMap<u32, String>,
        }
        let parsed: Root = from_tree(&root).unwrap();
        assert_eq!(parsed.names[&10], "ten");
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Level {
        Debug,
        Info,
        Custom(u8),
        Range(u8, u8),
        Named { at: u8 },
    }

    #[test]
    fn enums_read_from_strings_and_single_key_maps() {
        #[derive(Debug, Deserialize)]
        struct Root {
            levels: Vec<Level>,
        }
        let custom = tree(&[("custom", int(3))]);
        let range = tree(&[("range", s("[1, 2]", env("X")))]);
        let named = tree(&[("named.at", int(4))]);
        let list = Value::new(
            ValueKind::List(vec![
                s("debug", file(1)),
                s(" info ", file(1)),
                custom,
                range,
                named,
            ]),
            file(1),
        );
        let parsed: Root = from_tree(&tree(&[("levels", list)])).unwrap();
        assert_eq!(
            parsed.levels,
            [
                Level::Debug,
                Level::Info,
                Level::Custom(3),
                Level::Range(1, 2),
                Level::Named { at: 4 }
            ]
        );
    }

    #[test]
    fn an_unknown_variant_lists_the_choices() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            level: Level,
        }
        let error =
            from_tree::<Root>(&tree(&[("level", s("loud", env("APP_LEVEL")))])).unwrap_err();
        assert_eq!(error.key(), "level");
        assert!(error.message().contains("`debug`"), "{error}");
        assert_eq!(error.origin.as_deref(), Some(&env("APP_LEVEL")));
    }

    #[test]
    fn unknown_fields_are_refused_when_the_struct_asks() {
        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Root {
            port: u16,
        }
        let error = from_tree::<Root>(&tree(&[("port", int(1)), ("prot", int(2))])).unwrap_err();
        assert_eq!(error.key(), "prot");
        assert!(error.message().contains("unknown field"), "{error}");
    }

    #[test]
    fn newtypes_and_units_pass_through() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct Port(u16);
        #[derive(Debug, Deserialize, PartialEq)]
        struct Root {
            port: Port,
            nothing: (),
        }
        let root = tree(&[
            ("port", s("81", env("P"))),
            ("nothing", Value::new(ValueKind::Null, file(1))),
        ]);
        assert_eq!(from_tree::<Root>(&root).unwrap().port, Port(81));
    }

    #[test]
    fn missing_yields_none_for_options_only() {
        assert_eq!(Option::<u8>::deserialize(Missing).unwrap(), None);
        assert!(u8::deserialize(Missing).is_err());
    }

    #[test]
    fn a_list_too_long_for_a_tuple_is_an_error() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            pair: (u8, u8),
        }
        let error = from_tree::<Root>(&tree(&[("pair", s("[1, 2, 3]", env("P")))])).unwrap_err();
        assert_eq!(error.key(), "pair");
        assert!(error.message().contains("invalid length"), "{error}");
    }

    #[test]
    fn every_message_has_a_form_without_the_value() {
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            port: u16,
            level: Level,
            ports: Vec<u16>,
        }
        let check = |key: &str, value: &str, hidden: &str| {
            let mut entries = vec![
                ("port", s("1", env("P"))),
                ("level", s("debug", env("L"))),
                ("ports", s("[1]", env("PS"))),
            ];
            entries.retain(|(k, _)| *k != key);
            entries.push((key, s(value, env("X"))));
            let error = from_tree::<Root>(&tree(&entries)).unwrap_err();
            assert!(error.message().contains("cret"), "{error}");
            assert!(!error.hidden_message().contains("cret"));
            assert_eq!(error.hidden_message(), hidden);
        };
        check(
            "port",
            "se\\\"cret",
            "invalid value: a string, expected u16",
        );
        check(
            "level",
            "se\\\"cret",
            "unknown variant, expected one of `debug`, `info`, `custom`, `range`, `named`",
        );
        check("ports", "[se\\\"cret", "cannot read a string as a sequence");
    }

    #[test]
    fn display_puts_key_message_and_origin_together() {
        let root = tree(&[("port", s("x", env("APP_PORT")))]);
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Root {
            port: u16,
        }
        let error = from_tree::<Root>(&root).unwrap_err();
        assert_eq!(
            error.to_string(),
            "port: invalid value: string \"x\", expected u16 (environment variable APP_PORT)"
        );
    }
}
