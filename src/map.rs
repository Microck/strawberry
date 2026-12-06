//! Decoder for the original game's little-endian BinaryPacker map container.

use std::{borrow::Cow, fmt};

pub const MAX_MAP_BYTES: usize = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_EXPANDED_RLE: usize = 64 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct Map<'a> {
    pub name: &'a str,
    pub root: Node<'a>,
}

#[derive(Debug, PartialEq)]
pub struct Node<'a> {
    pub name: &'a str,
    pub attributes: Vec<(&'a str, Value<'a>)>,
    pub children: Vec<Node<'a>>,
}

#[derive(Debug, PartialEq)]
pub enum Value<'a> {
    Bool(bool),
    Byte(u8),
    Short(i16),
    Int(i32),
    Float(f32),
    Text(Cow<'a, str>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct MapError {
    pub offset: usize,
    pub reason: &'static str,
}

impl fmt::Display for MapError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "map byte {}: {}", self.offset, self.reason)
    }
}
impl std::error::Error for MapError {}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
    strings: Vec<&'a str>,
    rle_left: usize,
}

impl<'a> Reader<'a> {
    fn error(&self, reason: &'static str) -> MapError {
        MapError {
            offset: self.offset,
            reason,
        }
    }

    fn rest(&self) -> usize {
        self.data.len() - self.offset
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], MapError> {
        if n > self.rest() {
            return Err(self.error("truncated field"));
        }
        let start = self.offset;
        self.offset += n;
        Ok(&self.data[start..self.offset])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], MapError> {
        let mut bytes = [0; N];
        bytes.copy_from_slice(self.take(N)?);
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, MapError> {
        Ok(self.take(1)?[0])
    }

    fn short(&mut self) -> Result<u16, MapError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn text(&mut self) -> Result<&'a str, MapError> {
        let mut size = 0u32;
        for shift in [0, 7, 14, 21, 28] {
            let b = self.byte()?;
            if shift == 28 && b > 7 {
                return Err(self.error("string length overflow"));
            }
            size |= u32::from(b & 127) << shift;
            if b & 128 == 0 {
                let text = self.take(size as usize)?;
                return std::str::from_utf8(text).map_err(|_| self.error("invalid UTF-8"));
            }
        }
        Err(self.error("unterminated string length"))
    }

    fn resolved(&mut self) -> Result<&'a str, MapError> {
        let id = usize::from(self.short()?);
        self.strings
            .get(id)
            .copied()
            .ok_or_else(|| self.error("string table index out of bounds"))
    }

    fn expanded(&mut self) -> Result<String, MapError> {
        let count = i16::from_le_bytes(self.array()?);
        if count < 0 || count % 2 != 0 {
            return Err(self.error("invalid run-length string byte count"));
        }
        let compressed = self.take(count as usize)?;
        let bytes = compressed
            .chunks_exact(2)
            .map(|p| usize::from(p[0]) * char::from(p[1]).len_utf8())
            .sum();
        self.rle_left = self
            .rle_left
            .checked_sub(bytes)
            .ok_or_else(|| self.error("run-length expansion limit exceeded"))?;
        let mut value = String::with_capacity(bytes);
        for pair in compressed.chunks_exact(2) {
            value.extend(std::iter::repeat_n(
                char::from(pair[1]),
                usize::from(pair[0]),
            ));
        }
        Ok(value)
    }

    fn value(&mut self) -> Result<Value<'a>, MapError> {
        match self.byte()? {
            0 => Ok(Value::Bool(self.byte()? != 0)),
            1 => Ok(Value::Byte(self.byte()?)),
            2 => Ok(Value::Short(i16::from_le_bytes(self.array()?))),
            3 => Ok(Value::Int(i32::from_le_bytes(self.array()?))),
            4 => Ok(Value::Float(f32::from_le_bytes(self.array()?))),
            5 => Ok(Value::Text(Cow::Borrowed(self.resolved()?))),
            6 => Ok(Value::Text(Cow::Borrowed(self.text()?))),
            7 => Ok(Value::Text(Cow::Owned(self.expanded()?))),
            _ => Err(self.error("unknown attribute encoding")),
        }
    }

    fn node(&mut self, depth: usize) -> Result<Node<'a>, MapError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("maximum nesting depth exceeded"));
        }
        let name = self.resolved()?;
        let n = usize::from(self.byte()?);
        let mut attributes = Vec::with_capacity(n);
        for _ in 0..n {
            attributes.push((self.resolved()?, self.value()?));
        }
        let n = usize::from(self.short()?);
        if n > self.rest() / 5 {
            return Err(self.error("child count exceeds remaining file"));
        }
        let mut children = Vec::with_capacity(n.min(32));
        for _ in 0..n {
            children.push(self.node(depth + 1)?);
        }
        Ok(Node {
            name,
            attributes,
            children,
        })
    }
}

/// Decode one original binary map without interpreting or discarding unknown
/// entity names. All borrowed strings remain tied to the input buffer.
pub fn decode(bytes: &[u8]) -> Result<Map<'_>, MapError> {
    let mut reader = Reader {
        data: bytes,
        offset: 0,
        strings: Vec::new(),
        rle_left: MAX_EXPANDED_RLE,
    };
    if bytes.len() > MAX_MAP_BYTES {
        return Err(reader.error("map size limit exceeded"));
    }
    if reader.text()? != "CELESTE MAP" {
        return Err(reader.error("incorrect map signature"));
    }
    let name = reader.text()?;
    let count = usize::from(reader.short()?);
    if count > reader.rest().saturating_sub(5) {
        return Err(reader.error("lookup table count exceeds remaining file"));
    }
    for _ in 0..count {
        let text = reader.text()?;
        reader.strings.push(text);
    }
    let root = reader.node(0)?;
    if reader.rest() != 0 {
        return Err(reader.error("trailing data after root node"));
    }
    Ok(Map { name, root })
}
