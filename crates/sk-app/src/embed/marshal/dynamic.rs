use serde::ser::{Serialize, Serializer};

use super::{buffer, engine, read_str, Error, Js, Key, Map, Value};
use crate::embed::{native_buffer, NativeBuffer};

/// A module value whose type the host discovers at call time.
#[derive(Debug)]
pub enum Dynamic {
    Missing,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Bytes(Vec<u8>),
    NativeBuffer(NativeBuffer),
    File(String),
    Array(Vec<Self>),
    Record(Vec<(String, Self)>),
}

impl Dynamic {
    pub fn number(n: f64) -> Result<Self, &'static str> {
        if !n.is_finite() || n.abs() > 9_007_199_254_740_991.0 {
            return Err("use a finite number in the JS safe integer range, or pass a string");
        }
        Ok(Self::Number(n))
    }
}

impl Serialize for Dynamic {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Missing | Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Number(n) => serializer.serialize_f64(*n),
            Self::String(s) => serializer.serialize_str(s),
            Self::Bytes(b) => serializer.serialize_bytes(b),
            Self::NativeBuffer(b) => b.serialize(serializer),
            Self::File(_) => Err(serde::ser::Error::custom(
                "a disk-backed File is input only",
            )),
            Self::Array(a) => serializer.collect_seq(a),
            Self::Record(fields) => serializer.collect_map(fields.iter().map(|(k, v)| (k, v))),
        }
    }
}

#[cfg(feature = "types")]
impl specta::Type for Dynamic {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        types.define::<specta_typescript::Unknown>()
    }
}

impl Js<'_, '_> {
    fn copied_string(&self, value: Value) -> Result<String, Error> {
        // SAFETY: value is live and no JS runs before the copy.
        let text = unsafe { read_str(self.context(), value) }
            .ok_or_else(|| Error::Message("expected a string".into()))?;
        Ok(text?.into_owned())
    }

    pub(crate) fn dynamic(self) -> Result<Dynamic, Error> {
        let v = self.value;
        if v.is_undefined() {
            return Ok(Dynamic::Missing);
        }
        if v.is_null() {
            return Ok(Dynamic::Null);
        }
        if let Some(b) = v.as_bool() {
            return Ok(Dynamic::Bool(b));
        }
        if let Some(n) = v.as_number() {
            return Dynamic::number(n).map_err(|reason| Error::Message(reason.into()));
        }
        let context = self.context();
        if v.is_cell() {
            if let Some(buffer) = native_buffer::argument(context, v)? {
                return Ok(Dynamic::NativeBuffer(buffer));
            }
            // SAFETY: v is a live argument. Only the runtime can attest the file's disk backing.
            if let Some(path) =
                unsafe { sk_runtime::redjs::webapi::file::path_of(context.raw(), v.0) }
            {
                return path
                    .into_os_string()
                    .into_string()
                    .map(Dynamic::File)
                    .map_err(|_| Error::Message("the native file path is not valid UTF-8".into()));
            }
        }
        match context.kind(v) {
            5 => Ok(Dynamic::String(self.copied_string(v)?)),
            8 => {
                let _entered = self.walk.enter(v)?;
                let mut map = Map::new(&self, v)?;
                let mut fields = Vec::new();
                while let Some((key, value)) = map.next_property()? {
                    if !value.is_undefined() {
                        fields.push((
                            self.copied_string(key)?,
                            self.child(Key::Name(key), value).dynamic()?,
                        ));
                    }
                }
                Ok(Dynamic::Record(fields))
            }
            10 => {
                let _entered = self.walk.enter(v)?;
                let len = context.array_length(v).map_err(engine)?;
                let mut items = Vec::with_capacity(len.min(1 << 16) as usize);
                for i in 0..len {
                    let value = context.get_index(v, i).map_err(engine)?;
                    items.push(if value.is_undefined() {
                        Dynamic::Null
                    } else {
                        self.child(Key::Index(i), value).dynamic()?
                    });
                }
                Ok(Dynamic::Array(items))
            }
            11 | 12 => {
                let view = buffer(context, v)
                    .filter(|b| !b.shared)
                    .ok_or_else(|| Error::Message("pass an unshared ArrayBuffer or view".into()))?;
                // SAFETY: v owns the view. Copy before any later getter can detach its buffer.
                Ok(Dynamic::Bytes(unsafe { view.bytes() }.to_vec()))
            }
            _ => Err(Error::Message(
                "expected a scalar, array, record or byte view".into(),
            )),
        }
    }
}
