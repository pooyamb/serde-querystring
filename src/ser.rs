use std::fmt;

use _serde::{ser, Serialize, Serializer as _};

use crate::{Error, ErrorKind, ParseMode};

/// Serialize a struct or map into a query string without a leading `?`.
///
/// Fields are emitted in serialization order. `None` fields are omitted.
/// Choose the same [`ParseMode`] when deserializing the result.
///
/// ```
/// # use _serde as serde;
/// use serde::Serialize;
/// use serde_querystring::{to_string, ParseMode};
///
/// #[derive(Serialize)]
/// # #[serde(crate = "_serde")]
/// struct Search<'a> {
///     tag: Vec<&'a str>,
///     page: Option<u32>,
/// }
///
/// let params = Search { tag: vec!["a+b", "two words"], page: None };
/// assert_eq!(to_string(&params, ParseMode::Duplicate)?, "tag=a%2Bb&tag=two+words");
/// assert_eq!(to_string(&params, ParseMode::Delimiter(b','))?, "tag=a%2Bb,two+words");
/// assert_eq!(to_string(&params, ParseMode::Brackets)?, "tag[0]=a%2Bb&tag[1]=two+words");
/// # Ok::<(), serde_querystring::Error>(())
/// ```
///
/// # Errors
///
/// Returns an error for shapes the selected mode cannot represent. Sequences
/// require scalar elements. Nested maps, structs and variants with data require
/// bracket mode, where brackets in key names are reserved for nesting.
/// An empty list requires delimiter mode. A delimited list cannot end in
/// an empty element or contain an unescaped delimiter in an encoded element.
pub fn to_string<T: ?Sized + Serialize>(value: &T, mode: ParseMode) -> Result<String, Error> {
    let mut query = Query {
        mode,
        key: String::new(),
        output: String::with_capacity(64),
    };
    if let Err(mut error) = value.serialize(Serializer(&mut query, Slot::Root)) {
        if error.value.is_empty() {
            error.value = query.key;
        }
        return Err(error);
    }
    Ok(query.output)
}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error::new(ErrorKind::Other).message(msg.to_string())
    }
}

fn unsupported(message: &str) -> Error {
    Error::new(ErrorKind::InvalidType).message(message.to_owned())
}

// Reuse the encoded path for siblings and repeated keys. Values go directly
// into the output, without first building a tree of intermediate values.
struct Query {
    mode: ParseMode,
    key: String,
    output: String,
}

impl Query {
    fn start_key(&mut self) {
        if !self.output.is_empty() {
            self.output.push('&');
        }
        self.output.push_str(&self.key);
    }

    fn start_pair(&mut self, index: Option<usize>) {
        self.start_key();
        if let Some(index) = index {
            self.output.push('[');
            write_number(&mut self.output, index);
            self.output.push(']');
        }
        self.output.push('=');
    }
}

fn write_number<T: lexical::ToLexical>(output: &mut String, value: T) {
    let mut buf = [0; lexical::BUFFER_SIZE];
    let digits = value.to_lexical(&mut buf);
    output.push_str(std::str::from_utf8(digits).expect("lexical writes ASCII numbers"));
}

fn form_safe(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_')
}

fn encode(output: &mut String, data: &[u8], separator: Option<u8>) {
    const HEX: &[u8] = b"0123456789ABCDEF";
    for &byte in data {
        match byte {
            b' ' if separator != Some(b'+') => output.push('+'),
            _ if form_safe(byte) && separator != Some(byte) => output.push(char::from(byte)),
            _ => {
                output.push('%');
                output.push(char::from(HEX[(byte >> 4) as usize]));
                output.push(char::from(HEX[(byte & 15) as usize]));
            }
        }
    }
}

enum Slot {
    Root,
    Key,
    Value,
    Element,
}

struct Serializer<'a>(&'a mut Query, Slot);

impl<'a> Serializer<'a> {
    fn scalar(self) -> Result<&'a mut String, Error> {
        match self.1 {
            Slot::Root => return Err(unsupported("expected a struct or map at the root")),
            Slot::Key => return Ok(&mut self.0.key),
            Slot::Value => self.0.start_pair(None),
            Slot::Element => {}
        }
        Ok(&mut self.0.output)
    }

    fn variant(self, name: &str) -> Result<Self, Error> {
        if !matches!((&self.1, self.0.mode), (Slot::Value, ParseMode::Brackets)) {
            return Err(unsupported("variants with data require a bracket field"));
        }
        self.0.key.push('[');
        Serializer(self.0, Slot::Key).serialize_str(name)?;
        self.0.key.push(']');
        Ok(self)
    }
}

macro_rules! serialize_numbers {
    ($($method:ident: $ty:ty),+) => {$(
        fn $method(self, value: $ty) -> Result<(), Error> {
            write_number(self.scalar()?, value);
            Ok(())
        }
    )+};
}

impl<'a> ser::Serializer for Serializer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Sequence<'a>;
    type SerializeTuple = Sequence<'a>;
    type SerializeTupleStruct = Sequence<'a>;
    type SerializeTupleVariant = Sequence<'a>;
    type SerializeMap = Map<'a>;
    type SerializeStruct = Map<'a>;
    type SerializeStructVariant = Map<'a>;

    serialize_numbers! {
        serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64, serialize_i128: i128,
        serialize_u8: u8, serialize_u16: u16, serialize_u32: u32, serialize_u64: u64, serialize_u128: u128,
        serialize_f32: f32, serialize_f64: f64
    }

    fn serialize_bool(self, value: bool) -> Result<(), Error> {
        self.scalar()?
            .push_str(if value { "true" } else { "false" });
        Ok(())
    }

    fn serialize_char(self, value: char) -> Result<(), Error> {
        self.serialize_str(value.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, value: &str) -> Result<(), Error> {
        if !matches!(
            (&self.1, self.0.mode),
            (Slot::Element, ParseMode::Delimiter(_))
        ) && value.bytes().all(form_safe)
        {
            self.scalar()?.push_str(value);
            return Ok(());
        }
        self.serialize_bytes(value.as_bytes())
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<(), Error> {
        let separator = match (&self.1, self.0.mode) {
            (Slot::Key, ParseMode::Brackets) if value.contains(&b'[') || value.contains(&b']') => {
                return Err(unsupported("brackets are reserved in key names"));
            }
            (Slot::Element, ParseMode::Delimiter(d)) => Some(d),
            _ => None,
        };
        encode(self.scalar()?, value, separator);
        Ok(())
    }

    fn serialize_none(self) -> Result<(), Error> {
        match self.1 {
            Slot::Value => Ok(()),
            _ => Err(unsupported("None can only be omitted for a field")),
        }
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Error> {
        Err(unsupported(
            "unit values have no query string representation",
        ))
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        let query = self.variant(variant)?.0;
        let start = query.output.len();
        value.serialize(Serializer(query, Slot::Value))?;
        if query.output.len() == start {
            // A bare key preserves the variant even when its payload is None.
            query.start_key();
        }
        Ok(())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Sequence<'a>, Error> {
        if !matches!(self.1, Slot::Value) || matches!(self.0.mode, ParseMode::UrlEncoded) {
            return Err(unsupported(
                "expected a sequence field in duplicate, delimiter or bracket mode",
            ));
        }
        if let ParseMode::Delimiter(d) = self.0.mode {
            if !d.is_ascii_graphic() || matches!(d, b'&' | b'%' | b'#') {
                return Err(Error::new(ErrorKind::InvalidEncoding)
                    .message("invalid query string delimiter".into()));
            }
        }
        Ok(Sequence {
            query: self.0,
            count: 0,
            last_empty: false,
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Sequence<'a>, Error> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Sequence<'a>, Error> {
        self.serialize_tuple(len)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Sequence<'a>, Error> {
        self.variant(variant)?.serialize_tuple(len)
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Map<'a>, Error> {
        match (self.1, self.0.mode) {
            (Slot::Root, _) | (Slot::Value, ParseMode::Brackets) => Ok(Map {
                prefix: self.0.key.len(),
                start: self.0.output.len(),
                query: self.0,
            }),
            _ => Err(unsupported("nested structs and maps require bracket mode")),
        }
    }

    fn serialize_struct(self, _: &'static str, len: usize) -> Result<Map<'a>, Error> {
        self.serialize_map(Some(len))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Map<'a>, Error> {
        self.variant(variant)?.serialize_map(Some(len))
    }
}

struct Map<'a> {
    query: &'a mut Query,
    prefix: usize,
    start: usize,
}

impl ser::SerializeMap for Map<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Error> {
        if self.query.key.len() != self.prefix {
            return Err(unsupported("missing map value"));
        }
        if self.prefix != 0 {
            self.query.key.push('[');
        }
        let start = self.query.key.len();
        key.serialize(Serializer(self.query, Slot::Key))?;
        if start == self.query.key.len() {
            return Err(unsupported("empty key"));
        }
        if self.prefix != 0 {
            self.query.key.push(']');
        }
        Ok(())
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        if self.query.key.len() == self.prefix {
            return Err(unsupported("missing map key"));
        }
        value.serialize(Serializer(self.query, Slot::Value))?;
        self.query.key.truncate(self.prefix);
        Ok(())
    }

    fn end(self) -> Result<(), Error> {
        if self.prefix != self.query.key.len() {
            return Err(unsupported("missing map value"));
        }
        if self.prefix != 0 && self.start == self.query.output.len() {
            self.query.start_pair(None);
        }
        Ok(())
    }
}

macro_rules! serialize_struct {
    ($name:ident) => {
        impl ser::$name for Map<'_> {
            type Ok = ();
            type Error = Error;

            fn serialize_field<T: ?Sized + Serialize>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> Result<(), Error> {
                ser::SerializeMap::serialize_entry(self, key, value)
            }

            fn end(self) -> Result<(), Error> {
                ser::SerializeMap::end(self)
            }
        }
    };
}

serialize_struct!(SerializeStruct);
serialize_struct!(SerializeStructVariant);

struct Sequence<'a> {
    query: &'a mut Query,
    count: usize,
    last_empty: bool,
}

impl Sequence<'_> {
    fn push<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
        match self.query.mode {
            ParseMode::Delimiter(d) if self.count != 0 => self.query.output.push(char::from(d)),
            ParseMode::Brackets => self.query.start_pair(Some(self.count)),
            _ => self.query.start_pair(None),
        }

        let start = self.query.output.len();
        value.serialize(Serializer(self.query, Slot::Element))?;
        if let ParseMode::Delimiter(d) = self.query.mode {
            // The reader splits before decoding. Even an escape or a number
            // can contain the delimiter (e.g. '2' in "%20").
            let item = &self.query.output.as_bytes()[start..];
            if item.contains(&d) {
                return Err(Error::new(ErrorKind::InvalidEncoding)
                    .message("delimiter occurs in an encoded element".into()));
            }
            self.last_empty = item.is_empty();
        }
        self.count += 1;
        Ok(())
    }

    fn finish(self) -> Result<(), Error> {
        if self.count == 0 {
            if matches!(self.query.mode, ParseMode::Delimiter(_)) {
                self.query.start_pair(None);
            } else {
                return Err(Error::new(ErrorKind::InvalidLength).message("empty sequence".into()));
            }
        }
        if self.last_empty {
            return Err(Error::new(ErrorKind::InvalidLength)
                .message("a delimited sequence cannot end with an empty element".into()));
        }
        Ok(())
    }
}

macro_rules! serialize_sequence {
    ($name:ident, $method:ident) => {
        impl ser::$name for Sequence<'_> {
            type Ok = ();
            type Error = Error;

            fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Error> {
                self.push(value)
            }

            fn end(self) -> Result<(), Error> {
                self.finish()
            }
        }
    };
}

serialize_sequence!(SerializeSeq, serialize_element);
serialize_sequence!(SerializeTuple, serialize_element);
serialize_sequence!(SerializeTupleStruct, serialize_field);
serialize_sequence!(SerializeTupleVariant, serialize_field);
