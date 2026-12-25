//! What a script gives names to, read from its text: how two scripts of two
//! mods are found to be about the same thing
//! ([`crate::resource::delta::apx`]).
//!
//! Only what stands outside of every function, bracket and block counts: a
//! script that asks `if (list == undefined) { list = []; … }` first is made
//! to stand beside others like it.
//!
//! The scripts of the game do not tell capital letters from small ones, so
//! `Show` and `show` are one name.

use std::collections::HashSet;

use super::compile::{Token, lex};

/// The names of a script.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Names {
    /// `function name() {…}`.
    pub functions: Vec<String>,
    /// `var name`; whether a function of the script uses it later, or the
    /// script is done with it when it ends.
    pub variables: Vec<(String, bool)>,
    /// `name = value;`, `a.b = value;`: the name and the value, where the
    /// script does not use the value that was there. One that does stands
    /// one after another with others like it.
    pub set: Vec<(String, String)>,
    /// `list[list.length] = {text: "…", …};`: the list, the text of the
    /// item, the item.
    pub items: Vec<(String, String, String)>,
    /// Every name and every text of the script, but for the names of the
    /// fields of an object it writes out.
    pub words: HashSet<String>,
}

fn sign(token: Option<&(Token, usize)>, sign: &str) -> bool {
    matches!(token, Some((Token::Sign(s), _)) if *s == sign)
}

fn name(token: Option<&(Token, usize)>) -> Option<&str> {
    match token {
        Some((Token::Name(name), _)) => Some(name),
        _ => None,
    }
}

/// Reads the names of a script. One that is not written right has none.
pub fn names(source: &str) -> Names {
    let Ok(tokens) = lex(source) else {
        return Names::default();
    };
    let mut out = Names::default();
    let used = |wanted: &str| {
        (tokens.iter())
            .filter(|(t, _)| matches!(t, Token::Name(n) if n.eq_ignore_ascii_case(wanted)))
            .count()
    };
    // Whether each open bracket is the body of a function, and whether the
    // next `{` opens one.
    let mut open: Vec<bool> = Vec::new();
    let mut body_at = None;
    let mut inside: HashSet<String> = HashSet::new();
    let mut own: HashSet<String> = HashSet::new();
    let mut at = 0;
    while at < tokens.len() {
        let before = at.checked_sub(1).and_then(|k| tokens.get(k));
        match &tokens[at].0 {
            Token::Sign("(" | "[") => open.push(false),
            Token::Sign("{") => {
                open.push(body_at == Some(open.len()));
                body_at = body_at.filter(|depth| *depth != open.len() - 1);
            }
            Token::Sign(")" | "]" | "}") => {
                open.pop();
            }
            Token::Text(text) => {
                out.words.insert(text.clone());
            }
            Token::Name(word) => {
                let key = sign(tokens.get(at + 1), ":") && (sign(before, "{") || sign(before, ","));
                if !key {
                    out.words.insert(word.clone());
                }
                let in_function = open.contains(&true);
                if in_function {
                    match name(before) {
                        Some("var") => own.insert(word.to_ascii_lowercase()),
                        _ => inside.insert(word.to_ascii_lowercase()),
                    };
                }
                if word == "function" {
                    body_at = Some(open.len());
                    let first = at + if sign(tokens.get(at + 1), "(") { 2 } else { 3 };
                    own.extend(
                        (first..)
                            .step_by(2)
                            .map_while(|k| name(tokens.get(k)).map(str::to_ascii_lowercase))
                            .take(tokens.len()),
                    );
                }
                let starts = before.is_none() || sign(before, ";") || sign(before, "}");
                if open.is_empty() && starts {
                    statement(&tokens[at..], &used, &mut out);
                }
            }
            _ => {}
        }
        at += 1;
    }
    for (name, kept) in &mut out.variables {
        let name = name.to_ascii_lowercase();
        *kept = inside.contains(&name) && !own.contains(&name);
    }
    out
}

/// Where a statement or a part of one ends: before `,` or `;`, or after the
/// body of a function.
fn end(tokens: &[(Token, usize)], comma: bool) -> usize {
    let mut depth = 0usize;
    for (k, (token, _)) in tokens.iter().enumerate() {
        match token {
            Token::Sign("(" | "[" | "{") => depth += 1,
            Token::Sign(")" | "]" | "}") => {
                depth = depth.saturating_sub(1);
                if depth == 0 && matches!(token, Token::Sign("}")) {
                    return k + 1;
                }
            }
            Token::Sign(";") if depth == 0 => return k,
            Token::Sign(",") if depth == 0 && comma => return k,
            Token::End => return k,
            _ => {}
        }
    }
    tokens.len()
}

/// The names of the statement `tokens` start with.
fn statement(tokens: &[(Token, usize)], used: &dyn Fn(&str) -> usize, out: &mut Names) {
    let text = |tokens: &[(Token, usize)]| {
        let mut text = String::new();
        for (token, _) in tokens {
            match token {
                Token::Number(n, _) => text += &n.to_string(),
                Token::Text(t) => text += &format!("{t:?}"),
                Token::Name(n) if n == "function" => text += "function ",
                Token::Name(n) => text += n,
                Token::Sign(s) => text += s,
                Token::End => {}
            }
        }
        text
    };
    match name(tokens.first()) {
        Some("function") => {
            out.functions.extend(name(tokens.get(1)).map(str::to_owned));
        }
        Some("var") => {
            let mut at = 1;
            while let Some(variable) = name(tokens.get(at)) {
                out.variables.push((variable.to_owned(), false));
                at += end(&tokens[at..], true);
                if !sign(tokens.get(at), ",") {
                    return;
                }
                at += 1;
            }
        }
        Some(first) => {
            let list = [".", "length"];
            let appends = sign(tokens.get(1), "[")
                && name(tokens.get(2)) == Some(first)
                && sign(tokens.get(3), list[0])
                && name(tokens.get(4)) == Some(list[1])
                && sign(tokens.get(5), "]")
                && sign(tokens.get(6), "=");
            if appends {
                let item = &tokens[7..7 + end(&tokens[7..], false)];
                let shown = item.windows(3).find_map(|w| match w {
                    [
                        (Token::Name(n), _),
                        (Token::Sign(":"), _),
                        (Token::Text(t), _),
                    ] if n == "text" => Some(t.clone()),
                    _ => None,
                });
                let item = text(item);
                out.items
                    .push((first.to_owned(), shown.unwrap_or_default(), item));
                return;
            }
            let mut path = first.to_owned();
            let mut last = first;
            let mut at = 1;
            while sign(tokens.get(at), ".")
                && let Some(part) = name(tokens.get(at + 1))
            {
                path = format!("{path}.{part}");
                last = part;
                at += 2;
            }
            if sign(tokens.get(at), "=") && used(last) == 1 {
                let value = &tokens[at + 1..];
                out.set.push((path, text(&value[..end(value, false)])));
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_a_script() {
        let found = names(
            "var a = 1, kept, n = 0;\n\
             if (list == undefined) { list = []; mFileMap.dmnu = 1; function no() {} }\n\
             list[list.length] = { text: \"Shop\", run: function () { a_b(); } };\n\
             mFileMap.shop = { mFile: \"x\" };\n\
             var old = show;\n\
             Show = function (x) { old(x + kept); var n = 1; };\n\
             Hide = function () { kept = 2; };\n\
             function tick(a) { return a; }\n\
             while (n < 3) { n = n + 1; }\n\
             n = n + 1; a.x();",
        );
        assert_eq!(found.functions, ["tick"]);
        let variables: Vec<(&str, bool)> = (found.variables.iter())
            .map(|(n, k)| (n.as_str(), *k))
            .collect();
        assert_eq!(
            variables,
            [("a", false), ("kept", true), ("n", false), ("old", true)]
        );
        let set: Vec<&str> = found.set.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(set, ["mFileMap.shop", "Hide"]);
        assert_eq!(found.items.len(), 1);
        assert_eq!(
            (found.items[0].0.as_str(), found.items[0].1.as_str()),
            ("list", "Shop")
        );
        assert!(found.words.contains("a_b") && !found.words.contains("run"));
    }

    #[test]
    fn what_is_no_script_has_no_names() {
        for source in [
            "\"open",
            "}}}}{",
            "var",
            "function",
            "a[a.length]",
            "a[a.length] =",
            "var ,",
        ] {
            let found = names(source);
            assert!(
                found.functions.is_empty() && found.set.is_empty(),
                "{source}"
            );
        }
    }
}
