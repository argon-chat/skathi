use sk_app::embed::__private::Dynamic;

use crate::{input, Slice};

pub(super) mod buffers;

const MISSING: u32 = 0;
const NULL: u32 = 1;
const BOOL: u32 = 2;
const NUMBER: u32 = 3;
const STRING: u32 = 4;
const BYTES: u32 = 5;
const ARRAY: u32 = 6;
const RECORD: u32 = 7;
const INTEGER: u32 = 8;
const NATIVE_BUFFER: u32 = 9;
const HOST_FILE: u32 = 10;

#[repr(C)]
pub(super) struct Value {
    kind: u32,
    payload: Payload,
}

#[repr(C)]
struct Field {
    key: Slice,
    value: Value,
}

#[repr(C)]
union Payload {
    boolean: i32,
    number: f64,
    integer: i64,
    buffer: u64,
    string: Slice,
    bytes: Slice,
    array: List<Value>,
    record: List<Field>,
}

#[repr(C)]
struct List<T> {
    data: *const T,
    len: usize,
}

impl<T> Copy for List<T> {}
impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> List<T> {
    fn store(storage: &mut Vec<Vec<T>>, items: Vec<T>) -> Self {
        let list = Self {
            data: items.as_ptr(),
            len: items.len(),
        };
        storage.push(items);
        list
    }
}

/// Strings and bytes point into the arguments. Each nested table keeps a stable allocation.
pub(super) struct Views {
    arrays: Vec<Vec<Value>>,
    records: Vec<Vec<Field>>,
    task: Option<u64>,
    borrowed: Vec<u64>,
}

impl Drop for Views {
    fn drop(&mut self) {
        buffers::end_call(&self.borrowed);
    }
}

impl Views {
    pub(super) fn new(task: Option<u64>) -> Self {
        Self {
            arrays: Vec::new(),
            records: Vec::new(),
            task,
            borrowed: Vec::new(),
        }
    }

    pub(super) fn values(&mut self, args: &mut [Dynamic]) -> Vec<Value> {
        args.iter_mut().map(|arg| self.view(arg)).collect()
    }

    fn view(&mut self, value: &mut Dynamic) -> Value {
        let (kind, payload) = match value {
            Dynamic::Missing => (MISSING, Payload { integer: 0 }),
            Dynamic::Null => (NULL, Payload { integer: 0 }),
            Dynamic::Bool(b) => (
                BOOL,
                Payload {
                    boolean: i32::from(*b),
                },
            ),
            Dynamic::Number(n) => (NUMBER, Payload { number: *n }),
            Dynamic::String(s) => (
                STRING,
                Payload {
                    string: Slice::borrowed(s.as_bytes()),
                },
            ),
            Dynamic::Bytes(b) => (
                BYTES,
                Payload {
                    bytes: Slice::borrowed(b),
                },
            ),
            Dynamic::NativeBuffer(_) => {
                let Dynamic::NativeBuffer(bytes) = std::mem::replace(value, Dynamic::Missing)
                else {
                    unreachable!()
                };
                let buffer = buffers::lend(bytes, self.task);
                if self.task.is_none() {
                    self.borrowed.push(buffer);
                }
                (NATIVE_BUFFER, Payload { buffer })
            }
            Dynamic::File(path) => (
                HOST_FILE,
                Payload {
                    string: Slice::borrowed(path.as_bytes()),
                },
            ),
            Dynamic::Array(items) => {
                let items = self.values(items);
                (
                    ARRAY,
                    Payload {
                        array: List::store(&mut self.arrays, items),
                    },
                )
            }
            Dynamic::Record(fields) => {
                let items = fields
                    .iter_mut()
                    .map(|(key, value)| Field {
                        key: Slice::borrowed(key.as_bytes()),
                        value: self.view(value),
                    })
                    .collect();
                (
                    RECORD,
                    Payload {
                        record: List::store(&mut self.records, items),
                    },
                )
            }
        };
        Value { kind, payload }
    }
}

impl Value {
    pub(super) unsafe fn read(ptr: *const Self) -> Result<Dynamic, &'static str> {
        if ptr.is_null() || !ptr.is_aligned() {
            return Err("supply a value");
        }
        // SAFETY: the C caller lends the complete tree until this call returns.
        unsafe { (*ptr).decode(0) }
    }

    unsafe fn decode(&self, depth: usize) -> Result<Dynamic, &'static str> {
        if depth > 126 {
            return Err("reduce nesting or remove cycles from the value");
        }
        // SAFETY: kind selects the initialized union member. Each child has the same lifetime.
        unsafe {
            Ok(match self.kind {
                MISSING if depth == 0 => Dynamic::Missing,
                MISSING => {
                    return Err("use null or omit the field instead of nesting a missing value")
                }
                NULL => Dynamic::Null,
                BOOL => match self.payload.boolean {
                    0 => Dynamic::Bool(false),
                    1 => Dynamic::Bool(true),
                    _ => return Err("a boolean must be 0 or 1"),
                },
                NUMBER => Dynamic::number(self.payload.number)?,
                INTEGER => Dynamic::number(self.payload.integer as f64)?,
                STRING => Dynamic::String(self.payload.string.utf8()?.to_owned()),
                BYTES => Dynamic::Bytes(self.payload.bytes.bytes()?.to_vec()),
                NATIVE_BUFFER => Dynamic::NativeBuffer(buffers::take(self.payload.buffer)?),
                HOST_FILE => return Err("a disk-backed File is input only"),
                ARRAY => {
                    let list = self.payload.array;
                    Dynamic::Array(
                        input(list.data, list.len)?
                            .iter()
                            .map(|v| v.decode(depth + 1))
                            .collect::<Result<_, _>>()?,
                    )
                }
                RECORD => {
                    let list = self.payload.record;
                    Dynamic::Record(
                        input(list.data, list.len)?
                            .iter()
                            .map(|f| Ok((f.key.utf8()?.to_owned(), f.value.decode(depth + 1)?)))
                            .collect::<Result<_, &'static str>>()?,
                    )
                }
                _ => return Err("supply a known skathi_value kind"),
            })
        }
    }
}
