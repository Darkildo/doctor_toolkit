//! Detailed changes augment the bounded first-difference excerpt. Line
//! comparisons preserve line endings. JSON uses escaped JSON Pointer paths.
use serde_json::Value;
use similar::{DiffTag, TextDiff};
use std::time::Duration;

#[derive(Debug)]
pub struct Difference {
    pub location: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Default)]
pub struct Details {
    pub lines: Vec<Difference>,
    /// None for non-JSON, malformed or oversized inputs. Empty if only the
    /// serialized form changed (such as whitespace or object key order).
    pub fields: Option<Vec<Difference>>,
    pub clipped: bool,
}

const MAX_LINES: usize = 60_000;

struct Budget {
    left: usize,
    clipped: bool,
}

impl Budget {
    fn push(
        &mut self,
        out: &mut Vec<Difference>,
        location: String,
        mut before: String,
        mut after: String,
    ) {
        for side in [&mut before, &mut after] {
            if side.len() > 8192 {
                let mut end = 8192;
                while !side.is_char_boundary(end) {
                    end -= 1;
                }
                side.truncate(end);
                side.push('…');
                side.shrink_to_fit();
                self.clipped = true;
            }
        }
        let size = location.len() + before.len() + after.len() + size_of::<Difference>();
        if size > self.left || out.len() >= 512 {
            self.clipped = true;
            return;
        }
        self.left -= size;
        out.push(Difference {
            location,
            before,
            after,
        });
    }

    fn fields(
        &mut self,
        out: &mut Vec<Difference>,
        path: &mut String,
        old: Option<&Value>,
        new: Option<&Value>,
    ) {
        if self.clipped || old == new {
            return;
        }
        let len = path.len();
        match (old, new) {
            (Some(Value::Object(a)), Some(Value::Object(b))) => {
                for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                    path.push('/');
                    path.push_str(&key.replace('~', "~0").replace('/', "~1"));
                    self.fields(out, path, a.get(key), b.get(key));
                    path.truncate(len);
                    if self.clipped {
                        break;
                    }
                }
            }
            (Some(Value::Array(a)), Some(Value::Array(b))) => {
                for i in 0..a.len().max(b.len()) {
                    path.push('/');
                    path.push_str(&i.to_string());
                    self.fields(out, path, a.get(i), b.get(i));
                    path.truncate(len);
                    if self.clipped {
                        break;
                    }
                }
            }
            _ => self.push(
                out,
                format!("${path}"),
                old.map(ToString::to_string).unwrap_or_default(),
                new.map(ToString::to_string).unwrap_or_default(),
            ),
        }
    }
}

pub(super) fn details(file: &str, old: &str, new: &str, remaining: &mut usize) -> Details {
    let mut result = Details::default();
    let size = old.len() + new.len();
    if *remaining == 0
        || size > 2 << 20
        || old.lines().chain(new.lines()).take(MAX_LINES + 1).count() > MAX_LINES
    {
        result.clipped = true;
        return result;
    }
    let initial = (*remaining).min(256 << 10);
    let mut budget = Budget {
        left: initial,
        clipped: false,
    };
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(100))
        .diff_lines(old, new);
    for op in diff.ops() {
        let (tag, a, b) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            continue;
        }
        let location = format!("-{},{} +{},{}", a.start + 1, a.len(), b.start + 1, b.len());
        let before = a.filter_map(|i| diff.old_slice(i)).collect();
        let after = b.filter_map(|i| diff.new_slice(i)).collect();
        budget.push(&mut result.lines, location, before, after);
        if budget.clipped {
            break;
        }
    }
    if !budget.clipped
        && size <= 512 << 10
        && file.ends_with(".json")
        && let (Ok(a), Ok(b)) = (serde_json::from_str(old), serde_json::from_str(new))
    {
        let mut fields = Vec::new();
        budget.fields(&mut fields, &mut String::new(), Some(&a), Some(&b));
        result.fields = Some(fields);
    }
    *remaining -= initial - budget.left;
    result.clipped = budget.clipped;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_far_apart_and_escaped_json_pointers() {
        let mut budget = 1 << 20;
        let old = "a\nkeep\nb\nkeep2\n";
        let new = "keep\nдва\nkeep2\nlast";
        let d = details("a.lua", old, new, &mut budget);
        assert_eq!(d.lines.len(), 3);
        assert_eq!(d.lines[0].before, "a\n");
        assert_eq!(d.lines[1].after, "два\n");
        assert_eq!(d.lines[2].after, "last");
        assert!(d.fields.is_none() && !d.clipped);
        let d = details(
            "a.json",
            r#"{"a/b~":[0,1],"gone":null}"#,
            r#"{"a/b~":[0,2],"new":false}"#,
            &mut budget,
        );
        let fields = d.fields.unwrap();
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].location, "$/a~1b~0/1");
        assert_eq!(fields[1].before, "null");
        assert!(fields[1].after.is_empty());
        assert_eq!(fields[2].after, "false");
        assert!(
            details("a.json", "[]", "[ ]", &mut budget)
                .fields
                .unwrap()
                .is_empty()
        );
        assert!(details("a.json", "[]", "[", &mut budget).fields.is_none());
    }

    #[test]
    fn honors_global_budget_and_line_caps() {
        let mut left = 512;
        let d = details("a", "first", "second", &mut left);
        assert!(left < 512 && !d.clipped);
        assert!(details("a", "a", &"ж".repeat(9000), &mut left).clipped);
        assert!(details("a", "a", &"\n".repeat(MAX_LINES), &mut left).clipped);
        let d = details("a", "a", &"ю".repeat(5000), &mut 20000);
        assert!(d.clipped && d.lines[0].after.ends_with('…'));
    }
}
