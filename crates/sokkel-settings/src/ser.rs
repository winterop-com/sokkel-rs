//! A serde `Serializer` into the value tree, used for field defaults and by
//! [`Value::from_serialize`].

use std::fmt;

use serde::ser::{self, Serialize};

use crate::value::{Map, Origin, Value, ValueKind};

/// Why a value could not be turned into a [`Value`]: an integer beyond 64
/// bits, or a map whose keys are not strings or numbers. A default that
/// fails this way is reported when the settings load.
///
/// ```
/// use sokkel_settings::{Origin, Value};
///
/// let error = Value::from_serialize(&u64::MAX, &Origin::Default).unwrap_err();
/// assert_eq!(error.to_string(), "18446744073709551615 is too large for a setting");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializeError(String);

impl fmt::Display for SerializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SerializeError {}

impl ser::Error for SerializeError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

type Result<T> = std::result::Result<T, SerializeError>;

/// Serializes into a [`Value`] whose every node has one origin.
pub(crate) struct ValueSerializer<'o> {
    origin: &'o Origin,
}

impl<'o> ValueSerializer<'o> {
    pub(crate) fn new(origin: &'o Origin) -> Self {
        Self { origin }
    }

    fn value(&self, kind: ValueKind) -> Value {
        Value::new(kind, self.origin.clone())
    }

    fn unsigned(self, v: u64) -> Result<Value> {
        i64::try_from(v)
            .map(|i| self.value(ValueKind::Int(i)))
            .map_err(|_| SerializeError(format!("{v} is too large for a setting")))
    }
}

impl<'o> ser::Serializer for ValueSerializer<'o> {
    type Ok = Value;
    type Error = SerializeError;
    type SerializeSeq = ListSerializer<'o>;
    type SerializeTuple = ListSerializer<'o>;
    type SerializeTupleStruct = ListSerializer<'o>;
    type SerializeTupleVariant = VariantSerializer<ListSerializer<'o>>;
    type SerializeMap = MapSerializer<'o>;
    type SerializeStruct = MapSerializer<'o>;
    type SerializeStructVariant = VariantSerializer<MapSerializer<'o>>;

    fn serialize_bool(self, v: bool) -> Result<Value> {
        Ok(self.value(ValueKind::Bool(v)))
    }
    fn serialize_i8(self, v: i8) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_i16(self, v: i16) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_i32(self, v: i32) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_i64(self, v: i64) -> Result<Value> {
        Ok(self.value(ValueKind::Int(v)))
    }
    fn serialize_u8(self, v: u8) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_u16(self, v: u16) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_u32(self, v: u32) -> Result<Value> {
        self.serialize_i64(v.into())
    }
    fn serialize_u64(self, v: u64) -> Result<Value> {
        self.unsigned(v)
    }
    fn serialize_i128(self, v: i128) -> Result<Value> {
        i64::try_from(v)
            .map(|i| self.value(ValueKind::Int(i)))
            .map_err(|_| SerializeError(format!("{v} is too large for a setting")))
    }
    fn serialize_u128(self, v: u128) -> Result<Value> {
        i64::try_from(v)
            .map(|i| self.value(ValueKind::Int(i)))
            .map_err(|_| SerializeError(format!("{v} is too large for a setting")))
    }
    fn serialize_f32(self, v: f32) -> Result<Value> {
        self.serialize_f64(v.into())
    }
    fn serialize_f64(self, v: f64) -> Result<Value> {
        Ok(self.value(ValueKind::Float(v)))
    }
    fn serialize_char(self, v: char) -> Result<Value> {
        Ok(self.value(ValueKind::String(v.to_string())))
    }
    fn serialize_str(self, v: &str) -> Result<Value> {
        Ok(self.value(ValueKind::String(v.to_owned())))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Value> {
        let items = v
            .iter()
            .map(|b| self.value(ValueKind::Int((*b).into())))
            .collect();
        Ok(self.value(ValueKind::List(items)))
    }
    fn serialize_none(self) -> Result<Value> {
        Ok(self.value(ValueKind::Null))
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Value> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<Value> {
        Ok(self.value(ValueKind::Null))
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Value> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Value> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Value> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Value> {
        let inner = value.serialize(ValueSerializer::new(self.origin))?;
        let mut map = Map::new();
        map.insert(variant.to_owned(), inner);
        Ok(self.value(ValueKind::Map(map)))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<ListSerializer<'o>> {
        Ok(ListSerializer {
            origin: self.origin,
            items: Vec::with_capacity(len.unwrap_or(0)),
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<ListSerializer<'o>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<ListSerializer<'o>> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Ok(VariantSerializer {
            variant,
            inner: self.serialize_seq(Some(len))?,
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapSerializer<'o>> {
        Ok(MapSerializer {
            origin: self.origin,
            map: Map::new(),
            key: None,
        })
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<MapSerializer<'o>> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Ok(VariantSerializer {
            variant,
            inner: self.serialize_map(Some(len))?,
        })
    }
}

/// Collects a list.
pub(crate) struct ListSerializer<'o> {
    origin: &'o Origin,
    items: Vec<Value>,
}

impl ListSerializer<'_> {
    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.items
            .push(value.serialize(ValueSerializer::new(self.origin))?);
        Ok(())
    }

    fn finish(self) -> Value {
        Value::new(ValueKind::List(self.items), self.origin.clone())
    }
}

impl ser::SerializeSeq for ListSerializer<'_> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeTuple for ListSerializer<'_> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeTupleStruct for ListSerializer<'_> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

/// Collects a map or a struct.
pub(crate) struct MapSerializer<'o> {
    origin: &'o Origin,
    map: Map,
    key: Option<String>,
}

impl MapSerializer<'_> {
    fn finish(self) -> Value {
        Value::new(ValueKind::Map(self.map), self.origin.clone())
    }

    fn field<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<()> {
        let value = value.serialize(ValueSerializer::new(self.origin))?;
        self.map.insert(key.to_owned(), value);
        Ok(())
    }
}

impl ser::SerializeMap for MapSerializer<'_> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        let key = key.serialize(ValueSerializer::new(self.origin))?;
        let key = match key.kind() {
            ValueKind::String(s) => s.clone(),
            ValueKind::Int(i) => i.to_string(),
            ValueKind::Bool(b) => b.to_string(),
            _ => {
                return Err(SerializeError(format!(
                    "a map key must be a string or a number, not {}",
                    key.describe()
                )));
            }
        };
        self.key = Some(key);
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let key = self
            .key
            .take()
            .ok_or_else(|| SerializeError("a map value came without its key".into()))?;
        self.field(&key, value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeStruct for MapSerializer<'_> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

/// Wraps a tuple or struct variant as `{ variant = ... }`.
pub(crate) struct VariantSerializer<S> {
    variant: &'static str,
    inner: S,
}

impl VariantSerializer<ListSerializer<'_>> {
    fn finish(self) -> Value {
        let origin = self.inner.origin.clone();
        let mut map = Map::new();
        map.insert(self.variant.to_owned(), self.inner.finish());
        Value::new(ValueKind::Map(map), origin)
    }
}

impl VariantSerializer<MapSerializer<'_>> {
    fn finish(self) -> Value {
        let origin = self.inner.origin.clone();
        let mut map = Map::new();
        map.insert(self.variant.to_owned(), self.inner.finish());
        Value::new(ValueKind::Map(map), origin)
    }
}

impl ser::SerializeTupleVariant for VariantSerializer<ListSerializer<'_>> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.inner.push(value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

impl ser::SerializeStructVariant for VariantSerializer<MapSerializer<'_>> {
    type Ok = Value;
    type Error = SerializeError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.inner.field(key, value)
    }
    fn end(self) -> Result<Value> {
        Ok(self.finish())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeMap;

    use serde::Serialize;

    use super::*;

    #[derive(Serialize)]
    enum Mode {
        Fast,
        Tuned(u8),
        Pair(u8, u8),
        Named { level: u8 },
    }

    #[derive(Serialize)]
    struct Sample {
        name: String,
        port: u16,
        ratio: f32,
        tags: Vec<&'static str>,
        nothing: Option<u8>,
        modes: Vec<Mode>,
        limits: BTreeMap<u32, bool>,
    }

    #[test]
    fn serializes_every_shape_into_the_tree() {
        let sample = Sample {
            name: "app".into(),
            port: 8080,
            ratio: 0.5,
            tags: vec!["a", "b"],
            nothing: None,
            modes: vec![
                Mode::Fast,
                Mode::Tuned(3),
                Mode::Pair(1, 2),
                Mode::Named { level: 9 },
            ],
            limits: BTreeMap::from([(7, true)]),
        };
        let value = Value::from_serialize(&sample, &Origin::Default).unwrap();
        assert_eq!(
            value.to_string(),
            concat!(
                r#"{ limits = { 7 = true }, modes = ["Fast", { Tuned = 3 }, "#,
                r#"{ Pair = [1, 2] }, { Named = { level = 9 } }], name = "app", "#,
                r#"nothing = null, port = 8080, ratio = 0.5, tags = ["a", "b"] }"#
            )
        );
        assert_eq!(value.get("port").unwrap().origin(), &Origin::Default);
    }

    #[test]
    fn refuses_an_unsigned_integer_beyond_i64() {
        let error = Value::from_serialize(&u64::MAX, &Origin::Default).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
    }
}
