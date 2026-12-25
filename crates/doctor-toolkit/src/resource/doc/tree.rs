//! JSON with the order of its keys kept, and its layout: what the sources of
//! resources are written in. An object or a list without further levels
//! goes on one line, so that a parameter, a point or a colour is one line.

use serde::de::{Deserialize, DeserializeOwned, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::Number;

use crate::{Error, Result};

/// A JSON value whose objects keep the order of their keys.
#[derive(Debug, Clone, PartialEq)]
pub enum Tree {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<Tree>),
    Object(Vec<(String, Tree)>),
}

/// Widest line of a list or an object written on one line.
const WIDTH: usize = 240;

impl Tree {
    /// Reads JSON text.
    pub fn parse(text: &[u8]) -> Result<Self> {
        serde_json::from_slice(text)
            .map_err(|e| Error::InvalidArgument(format!("not valid JSON: {e}")))
    }

    /// The tree of a value, in the order of its fields.
    pub fn of<T: Serialize>(value: &T) -> Result<Self> {
        let text = serde_json::to_vec(value).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        Self::parse(&text)
    }

    /// The value the tree describes. An error names the place in it.
    pub fn read<T: DeserializeOwned>(&self) -> Result<T> {
        // Through text: the numbers read as they are written in a file.
        read_text(self.to_text().as_bytes())
    }

    /// The text of a source file, with a line feed at its end.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn is_flat(&self) -> bool {
        !matches!(self, Self::List(_) | Self::Object(_))
    }

    /// Lists of plain values and objects of such lists go on one line.
    fn is_line(&self) -> bool {
        match self {
            Self::List(items) => items.iter().all(Self::is_flat),
            Self::Object(fields) => fields.iter().all(|(_, v)| match v {
                Self::List(items) => items.iter().all(Self::is_flat),
                Self::Object(fields) => fields.is_empty(),
                _ => true,
            }),
            _ => true,
        }
    }

    fn write_line(&self, out: &mut String) {
        match self {
            Self::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write_line(out);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (i, (name, value)) in fields.iter().enumerate() {
                    out.push_str(if i > 0 { ", " } else { " " });
                    out.push_str(&quoted(name));
                    out.push_str(": ");
                    value.write_line(out);
                }
                out.push_str(if fields.is_empty() { "}" } else { " }" });
            }
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Number(n) => out.push_str(&n.to_string()),
            Self::Text(t) => out.push_str(&quoted(t)),
        }
    }

    fn write(&self, out: &mut String, level: usize) {
        if self.is_flat() || (level > 0 && self.is_line()) {
            let at = out.len();
            self.write_line(out);
            // Long lists of plain values stay together: a line per number
            // would be no easier to read.
            let numbers = matches!(self, Self::List(_));
            if self.is_flat() || numbers || out.len() - at + 2 * level <= WIDTH {
                return;
            }
            out.truncate(at);
        }
        let indent = |out: &mut String, level: usize| {
            out.push('\n');
            out.extend(std::iter::repeat_n("  ", level));
        };
        match self {
            Self::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    indent(out, level + 1);
                    item.write(out, level + 1);
                }
                if !items.is_empty() {
                    indent(out, level);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (i, (name, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    indent(out, level + 1);
                    out.push_str(&quoted(name));
                    out.push_str(": ");
                    value.write(out, level + 1);
                }
                if !fields.is_empty() {
                    indent(out, level);
                }
                out.push('}');
            }
            _ => self.write_line(out),
        }
    }

    /// The field `name` of an object.
    pub fn field(&self, name: &str) -> Option<&Tree> {
        match self {
            Self::Object(fields) => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => n.as_f64(),
            _ => None,
        }
    }

    /// Whether the item can be named by `segment` of a path: its number in
    /// the list, or its `name`.
    fn position(items: &[Tree], segment: &str) -> Option<usize> {
        match segment.parse::<usize>() {
            Ok(n) => (n < items.len()).then_some(n),
            Err(_) => items
                .iter()
                .position(|i| i.field("name").and_then(Tree::text) == Some(segment)),
        }
    }

    /// The value at `path`: names of fields, numbers (from 0) or names of
    /// items of lists, separated by `/`.
    pub fn at(&self, path: &str) -> Option<&Tree> {
        let mut here = self;
        for segment in path.split('/').filter(|s| !s.is_empty()) {
            here = match here {
                Self::Object(_) => here.field(segment)?,
                Self::List(items) => &items[Self::position(items, segment)?],
                _ => return None,
            };
        }
        Some(here)
    }

    /// The edits that make `new` of this document. A list that got longer
    /// or shorter is one edit.
    pub fn diff(&self, new: &Self) -> Vec<TreeEdit> {
        let mut edits = Vec::new();
        self.diff_into(new, "", &mut edits);
        edits
    }

    fn diff_into(&self, new: &Self, path: &str, edits: &mut Vec<TreeEdit>) {
        let below = |name: &str| {
            if path.is_empty() {
                name.to_owned()
            } else {
                format!("{path}/{name}")
            }
        };
        match (self, new) {
            _ if self == new => {}
            (Self::Object(before), Self::Object(now)) => {
                for (name, _) in before {
                    if new.field(name).is_none() {
                        edits.push(TreeEdit::remove(&below(name)));
                    }
                }
                for (name, value) in now {
                    match self.field(name) {
                        Some(old) => old.diff_into(value, &below(name), edits),
                        None => edits.push(TreeEdit {
                            path: below(name),
                            value: Some(value.clone()),
                        }),
                    }
                }
            }
            (Self::List(before), Self::List(now))
                if before.len() == now.len() && !before.iter().all(Self::is_flat) =>
            {
                for (i, (old, value)) in before.iter().zip(now).enumerate() {
                    old.diff_into(value, &below(&i.to_string()), edits);
                }
            }
            _ => edits.push(TreeEdit {
                path: path.to_owned(),
                value: Some(new.clone()),
            }),
        }
    }

    /// Applies one edit.
    pub fn edit(&mut self, edit: &TreeEdit) -> Result<()> {
        let bad = |why: String| Error::InvalidArgument(format!("{}: {why}", edit.path));
        let mut segments: Vec<&str> = edit.path.split('/').filter(|s| !s.is_empty()).collect();
        let Some(last) = segments.pop() else {
            return Err(bad("name a field of the document".into()));
        };
        let mut here = self;
        for segment in segments {
            here = match here {
                Self::Object(fields) => {
                    let names = names_of(fields);
                    fields
                        .iter_mut()
                        .find(|(n, _)| n == segment)
                        .map(|(_, v)| v)
                        .ok_or_else(|| bad(format!("no field `{segment}`; there is {names}")))?
                }
                Self::List(items) => {
                    let n = items.len();
                    let at = Self::position(items, segment)
                        .ok_or_else(|| bad(format!("no item `{segment}` among {n}")))?;
                    &mut items[at]
                }
                _ => return Err(bad(format!("`{segment}`: nothing is below a plain value"))),
            };
        }
        match (here, &edit.value) {
            (Self::Object(fields), Some(value)) => {
                match fields.iter_mut().find(|(n, _)| n == last) {
                    Some((_, old)) => *old = value.clone(),
                    // A field left out because it has its usual value.
                    None => fields.push((last.to_owned(), value.clone())),
                }
            }
            (Self::Object(fields), None) => {
                let before = fields.len();
                fields.retain(|(n, _)| n != last);
                if fields.len() == before {
                    let names = names_of(fields);
                    return Err(bad(format!("no field `{last}`; there is {names}")));
                }
            }
            (Self::List(items), Some(value)) if last == "-" => items.push(value.clone()),
            (Self::List(items), value) => {
                let n = items.len();
                let at = Self::position(items, last)
                    .ok_or_else(|| bad(format!("no item `{last}` among {n}")))?;
                match value {
                    Some(value) => items[at] = value.clone(),
                    None => {
                        items.remove(at);
                    }
                }
            }
            _ => return Err(bad(format!("`{last}`: nothing is below a plain value"))),
        }
        Ok(())
    }
}

fn names_of(fields: &[(String, Tree)]) -> String {
    let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
    names.join(", ")
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// Reads JSON text into a value; an error names the line.
pub fn read_text<T: DeserializeOwned>(text: &[u8]) -> Result<T> {
    serde_json::from_slice(text)
        .map_err(|e| Error::InvalidArgument(format!("not a valid document: {e}")))
}

/// One edit of a document: the value at a path of it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TreeEdit {
    /// Names of fields, numbers (from 0) or names of items of lists,
    /// separated by `/`: `params/g_TintColor0/value`, `points/3/position/0`.
    /// `-` at the end adds an item to a list.
    pub path: String,
    /// The new value; none takes the field or the item out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Tree>,
}

impl TreeEdit {
    /// `path=value`; the value is JSON, or a text without quotes.
    pub fn parse(text: &str) -> Result<Self> {
        let (path, value) = text
            .split_once('=')
            .ok_or_else(|| Error::InvalidArgument(format!("`{text}`: write path=value")))?;
        let value = value.trim();
        Ok(Self {
            path: path.trim().to_owned(),
            value: Some(
                serde_json::from_str(value).unwrap_or_else(|_| Tree::Text(value.to_owned())),
            ),
        })
    }

    /// Takes out what is at `path`.
    pub fn remove(path: &str) -> Self {
        Self {
            path: path.trim().to_owned(),
            value: None,
        }
    }
}

impl Serialize for Tree {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Null => s.serialize_unit(),
            Self::Bool(b) => s.serialize_bool(*b),
            Self::Number(n) => n.serialize(s),
            Self::Text(t) => s.serialize_str(t),
            Self::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(fields) => {
                let mut map = s.serialize_map(Some(fields.len()))?;
                for (name, value) in fields {
                    map.serialize_entry(name, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Tree {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Of;
        impl<'de> Visitor<'de> for Of {
            type Value = Tree;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }

            fn visit_unit<E>(self) -> std::result::Result<Tree, E> {
                Ok(Tree::Null)
            }

            fn visit_bool<E>(self, v: bool) -> std::result::Result<Tree, E> {
                Ok(Tree::Bool(v))
            }

            fn visit_i64<E>(self, v: i64) -> std::result::Result<Tree, E> {
                Ok(Tree::Number(v.into()))
            }

            fn visit_u64<E>(self, v: u64) -> std::result::Result<Tree, E> {
                Ok(Tree::Number(v.into()))
            }

            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Tree, E> {
                Number::from_f64(v)
                    .map(Tree::Number)
                    .ok_or_else(|| E::custom("not a finite number"))
            }

            fn visit_str<E>(self, v: &str) -> std::result::Result<Tree, E> {
                Ok(Tree::Text(v.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Tree, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Tree::List(items))
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Tree, A::Error> {
                let mut fields: Vec<(String, Tree)> = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, Tree>()? {
                    if fields.iter().any(|(n, _)| *n == name) {
                        return Err(serde::de::Error::custom(format!(
                            "the field `{name}` is written twice"
                        )));
                    }
                    fields.push((name, value));
                }
                Ok(Tree::Object(fields))
            }
        }
        d.deserialize_any(Of)
    }
}

/// A 32-bit number written so that it reads back exactly: the shortest
/// decimal, or `"#7fc00000"` (the bits) for what JSON has no number for.
#[derive(Debug, Clone, Copy)]
pub struct Real(pub f32);

impl PartialEq for Real {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Serialize for Real {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let v = self.0;
        if !v.is_finite() {
            s.serialize_str(&format!("#{:08x}", v.to_bits()))
        } else if v.fract() == 0.0 && v.abs() < 1e7 && !(v == 0.0 && v.is_sign_negative()) {
            // 1 instead of 1.0.
            s.serialize_i64(v as i64)
        } else {
            s.serialize_f32(v)
        }
    }
}

impl<'de> Deserialize<'de> for Real {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        match Tree::deserialize(d)? {
            Tree::Number(n) => {
                let v = n.as_f64().unwrap_or(f64::NAN) as f32;
                if !v.is_finite() {
                    return Err(D::Error::custom(format!("{n} does not fit a number")));
                }
                Ok(Self(v))
            }
            Tree::Text(t) => bits(&t)
                .map(|b| Self(f32::from_bits(b)))
                .ok_or_else(|| D::Error::custom(format!("`{t}` is not a number"))),
            _ => Err(D::Error::custom("a number is expected")),
        }
    }
}

/// `#1a2b3c4d`: 32 bits.
pub fn bits(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    (digits.len() == 8)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

/// 32 bits written as `#1a2b3c4d`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bits(pub u32);

impl Bits {
    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl Serialize for Bits {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{:08x}", self.0))
    }
}

impl<'de> Deserialize<'de> for Bits {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        bits(&text).map(Self).ok_or_else(|| {
            serde::de::Error::custom(format!("`{text}`: write 8 hexadecimal digits after #"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_keeps_order_and_puts_plain_items_on_a_line() {
        let text = concat!(
            "{\n  \"zeta\": 1,\n  \"items\": [\n    { \"name\": \"b\", \"value\": [1, 0.5] },\n",
            "    { \"name\": \"a\", \"deep\": [] }\n  ],\n  \"empty\": {}\n}\n"
        );
        let tree = Tree::parse(text.as_bytes()).unwrap();
        assert_eq!(tree.to_text(), text);
        assert_eq!(Tree::of(&tree).unwrap(), tree);
        assert!(Tree::parse(b"{\"a\": 1, \"a\": 2}").is_err());
    }

    #[test]
    fn edits_go_by_field_number_and_name() {
        let mut tree =
            Tree::parse(br#"{"n": 1, "list": [{"name": "x", "v": [1, 2]}, {"name": "y"}]}"#)
                .unwrap();
        for edit in [
            "n=2",
            "list/x/v/1=7",
            "list/1/w=some text",
            "list/-={\"name\": \"z\"}",
        ] {
            tree.edit(&TreeEdit::parse(edit).unwrap()).unwrap();
        }
        tree.edit(&TreeEdit::remove("list/0/v/0")).unwrap();
        assert_eq!(
            tree,
            Tree::parse(
                br#"{"n": 2, "list": [{"name": "x", "v": [7]},
                    {"name": "y", "w": "some text"}, {"name": "z"}]}"#
            )
            .unwrap()
        );
        assert_eq!(tree.at("list/x/v/0").and_then(Tree::number), Some(7.0));
        for bad in ["=1", "list/q/v=1", "n/x=1", "list/9=1", "nothing/x=1"] {
            assert!(tree.edit(&TreeEdit::parse(bad).unwrap()).is_err(), "{bad}");
        }
        assert!(tree.edit(&TreeEdit::remove("list/0/q")).is_err());
        assert!(TreeEdit::parse("no value").is_err());
    }

    #[test]
    fn a_difference_is_the_edits_that_make_it() {
        let of = |t: &str| Tree::parse(t.as_bytes()).unwrap();
        let old = of(r#"{"a": 1, "b": [1, 2], "c": [{"x": 1}, {"x": 2}], "d": {"e": [], "f": 0}}"#);
        let new =
            of(r#"{"a": 1, "b": [1, 3], "c": [{"x": 1}, {"y": 2}], "d": {"e": [1], "f": 0}}"#);
        let edits = old.diff(&new);
        let paths: Vec<&str> = edits.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["b", "c/1/x", "c/1/y", "d/e"]);
        let mut made = old.clone();
        for edit in &edits {
            made.edit(edit).unwrap();
        }
        assert_eq!(made, new);
        assert!(old.diff(&old).is_empty());
    }

    #[test]
    fn numbers_read_back_bit_for_bit() {
        for bits in [
            0u32,
            0x8000_0000,
            0x3f80_0000,
            0x3dcc_cccd,
            0x7f80_0000,
            0x7fc0_1234,
            1,
            0x7f7f_ffff,
            0x4b18_967f,
            0xc479_ffff,
        ] {
            let text = serde_json::to_string(&Real(f32::from_bits(bits))).unwrap();
            let back: Real = serde_json::from_str(&text).unwrap();
            assert_eq!(back.0.to_bits(), bits, "{text}");
        }
        assert_eq!(serde_json::to_string(&Real(1.0)).unwrap(), "1");
        assert!(serde_json::from_str::<Real>("1e60").is_err());
        assert!(serde_json::from_str::<Real>("\"#12\"").is_err());
    }
}
