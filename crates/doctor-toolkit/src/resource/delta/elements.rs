//! The operations of a delta taken apart: what each addresses and gives, to
//! compare two deltas of one resource and to make a third of them
//! (`crate::mods::compare`, `crate::mods::reconcile`).

use serde_json::Value;

use super::{Delta, FORMAT, FORMAT_1, Kind};
use crate::{Error, Result};

/// The longest value [`Operation::value_text`] gives, in characters.
const MAX_TEXT: usize = 200;

/// One operation of a delta, apart from its document.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// What it addresses ([`Delta::targets`]).
    pub target: String,
    /// Everything it addresses, the target first ([`Delta::names`]).
    names: Vec<String>,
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
                // The numbers and names edits of a movie got in the file of
                // the author.
                if let Some(Value::Array(edits)) = fields.get_mut("edits") {
                    fields_of_edits(edits);
                    fields.remove("names");
                    fields.remove("beside");
                }
            }
            json
        };
        given(self) == given(other)
    }

    /// Whether the elements of the two have to do with each other: one
    /// element, or an element and a part of it.
    pub fn meets(&self, other: &Self) -> bool {
        // The names of a movie are those of its scripts, which do not tell
        // capital letters from small ones.
        let fold = self.tag() == "edits" && other.tag() == "edits";
        let same = |a: &str, b: &str| a == b || (fold && a.eq_ignore_ascii_case(b));
        let part = |whole: &str, part: &str| {
            let rest = part.get(whole.len()..);
            rest.is_some_and(|r| r.starts_with(", ")) && same(&part[..whole.len()], whole)
        };
        (self.names.iter())
            .any(|a| (other.names.iter()).any(|b| same(a, b) || part(a, b) || part(b, a)))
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
            "edits" => edits_text(&self.json["edits"]),
            _ => {
                let mut fields = self.json.clone();
                if let Some(fields) = fields.as_object_mut() {
                    fields.remove("op");
                    // Pixels say nothing to people; their number does.
                    fields.remove("header");
                    if let Some(Value::String(data)) = fields.get_mut("data") {
                        *data = format!("{} bytes", data.len() / 2);
                    }
                    // An emitter of a sound bank: how many ways it has to
                    // sound, and how many sounds it brings.
                    if let Some(emitter) = fields.remove("emitter") {
                        let count = |field: &str| emitter[field].as_array().map_or(0, Vec::len);
                        let (ways, new) = (count("variations"), count("new"));
                        let text = format!("{ways} variations, {new} new sounds");
                        fields.insert("sounds".into(), Value::String(text));
                    }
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

/// Leaves of the steps of an operation `edits` what they do.
fn fields_of_edits(edits: &mut [Value]) {
    for step in edits.iter_mut().filter_map(Value::as_object_mut) {
        for field in ["made", "old", "base"] {
            step.remove(field);
        }
    }
}

/// What edits of a movie do, for people: each by its kind, one with the most
/// telling of its values.
fn edits_text(edits: &Value) -> String {
    let edits: Vec<&Value> = (edits.as_array().into_iter().flatten())
        .map(|step| &step["edit"])
        .collect();
    let of = |edit: &Value| -> String {
        let kind = edit["op"].as_str().unwrap_or("edit").replace('_', " ");
        let value = match edit["op"].as_str() {
            // What stands last is what the script was written for.
            Some("script" | "replace_script") => {
                let code = edit["code"].as_str().unwrap_or_default().trim();
                let last = code.lines().last().unwrap_or_default();
                format!("`{}`", last.trim())
            }
            _ => {
                let mut fields = edit.clone();
                if let Some(fields) = fields.as_object_mut() {
                    fields.remove("op");
                    fields.remove("image");
                }
                fields.to_string()
            }
        };
        format!("{kind} {value}")
    };
    shorten(edits.iter().map(|e| of(e)).collect::<Vec<_>>().join("; "))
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
        self.names()
            .into_iter()
            .zip(ops)
            .map(|(names, json)| Operation {
                target: names.first().cloned().unwrap_or_default(),
                names,
                json,
            })
            .collect()
    }

    /// The delta of `operations`, taken from deltas of the kind `kind`.
    pub fn of_operations(kind: Kind, operations: &[Operation]) -> Result<Self> {
        let ops: Vec<&Value> = operations.iter().map(|o| &o.json).collect();
        // The lowest version that has the operations.
        let mut read = Err(Error::InvalidArgument("no version of a delta".into()));
        for format in FORMAT_1..=FORMAT {
            let document = serde_json::json!({ "format": format, "kind": kind, "ops": ops });
            let bytes = serde_json::to_vec(&document)
                .map_err(|e| Error::InvalidArgument(format!("delta document: {e}")))?;
            read = Self::parse(&bytes);
            if read.is_ok() {
                break;
            }
        }
        read
    }
}
