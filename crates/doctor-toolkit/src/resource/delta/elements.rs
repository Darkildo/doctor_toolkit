//! The operations of a delta taken apart: what each addresses and gives, to
//! compare two deltas of one resource and to make a third of them
//! (`crate::mods::compare`, `crate::mods::reconcile`).

use serde_json::Value;

use super::{Delta, FORMAT, Kind};
use crate::{Error, Result};

/// The longest value [`Operation::value_text`] gives, in characters.
const MAX_TEXT: usize = 200;

/// One operation of a delta, apart from its document.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// What it addresses ([`Delta::targets`]).
    pub target: String,
    json: Value,
}

impl Operation {
    fn tag(&self) -> &str {
        self.json["op"].as_str().unwrap_or_default()
    }

    /// Whether it takes the element away.
    pub fn removes(&self) -> bool {
        self.tag() == "remove"
    }

    /// Whether it adds an element that was not there.
    pub fn adds(&self) -> bool {
        self.tag().starts_with("add")
    }

    /// Whether both give their element the same, whatever each found there.
    pub fn same_result(&self, other: &Self) -> bool {
        let given = |op: &Self| {
            let mut json = op.json.clone();
            if let Some(fields) = json.as_object_mut() {
                fields.remove("old");
            }
            json
        };
        given(self) == given(other)
    }

    /// Whether the elements of the two have to do with each other: one
    /// element, or an element and a part of it.
    pub fn meets(&self, other: &Self) -> bool {
        let part = |whole: &str, part: &str| {
            part.strip_prefix(whole)
                .is_some_and(|rest| rest.starts_with(", "))
        };
        self.target == other.target
            || part(&self.target, &other.target)
            || part(&other.target, &self.target)
    }

    /// What it gives the element, for people.
    pub fn value_text(&self) -> String {
        match self.tag() {
            "remove" => "removed".to_owned(),
            "set" => match self.json.get("value").or(self.json.get("text")) {
                Some(value) => text(value),
                None => self.json.get("new").map_or_else(default, text),
            },
            "transform" => text(&self.json["matrix"]),
            "model" => self.json.get("model").map_or_else(default, text),
            _ => {
                let mut fields = self.json.clone();
                if let Some(fields) = fields.as_object_mut() {
                    fields.remove("op");
                }
                match self.adds() {
                    true => format!("added: {}", text(&fields)),
                    false => text(&fields),
                }
            }
        }
    }

    /// The value its author saw before, for people; `None` when the
    /// operation does not say, or there was none.
    pub fn old_text(&self) -> Option<String> {
        self.json.get("old").map(text)
    }
}

fn default() -> String {
    "the default".to_owned()
}

/// A value of a document in one line: strings as they are, a value named by
/// its kind (`{"int":4}`) without the name.
fn text(value: &Value) -> String {
    let inner = match value.as_object() {
        Some(fields) if fields.len() == 1 => fields.values().next().unwrap_or(value),
        _ => value,
    };
    let text = match inner {
        Value::String(text) => format!("`{text}`"),
        other => other.to_string(),
    };
    shorten(text)
}

/// `text`, cut to a length that fits a line of a report.
pub fn shorten(text: String) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

impl Delta {
    /// The operations, one by one.
    pub fn take_apart(&self) -> Vec<Operation> {
        let mut document: Value = serde_json::from_slice(&self.to_bytes()).unwrap_or_default();
        let ops = match document["ops"].take() {
            Value::Array(ops) => ops,
            _ => Vec::new(),
        };
        self.targets()
            .into_iter()
            .zip(ops)
            .map(|(target, json)| Operation { target, json })
            .collect()
    }

    /// The delta of `operations`, taken from deltas of the kind `kind`.
    pub fn of_operations(kind: Kind, operations: &[Operation]) -> Result<Self> {
        let ops: Vec<&Value> = operations.iter().map(|o| &o.json).collect();
        let document = serde_json::json!({ "format": FORMAT, "kind": kind, "ops": ops });
        let bytes = serde_json::to_vec(&document)
            .map_err(|e| Error::InvalidArgument(format!("delta document: {e}")))?;
        Self::parse(&bytes)
    }
}
