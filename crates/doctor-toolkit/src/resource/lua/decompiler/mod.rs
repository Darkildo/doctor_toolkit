//! Lua 5.0 decompiler: bytecode back to source.
//!
//! The output keeps the line numbers of the original script where it can and
//! compiles (with [`compile`](super::compile)) to the same instructions; the
//! scripts of The Godfather II carry full debug information (local names,
//! upvalue names, lines), which the decompiler relies on.

mod ast;
mod build;

use std::fmt;

use super::chunk::{Chunk, Constant, Proto};
use super::compiler::compile;

/// Result of decompiling a chunk.
#[derive(Debug, Clone)]
pub struct Decompiled {
    pub source: String,
    /// Functions that could not be decompiled: `source` is then a listing that
    /// does not compile, so that it cannot replace the script by mistake.
    pub errors: Vec<String>,
}

/// How a recompiled chunk relates to the original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comparison {
    /// The bytes are identical.
    Identical,
    /// Same instructions, constants and functions; debug information
    /// (lines, local variable ranges) differs.
    SameCode,
    /// The code differs; the text names the first difference.
    Different(String),
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Comparison::Identical => f.write_str("byte-identical"),
            Comparison::SameCode => f.write_str("same instructions (debug info differs)"),
            Comparison::Different(what) => write!(f, "different: {what}"),
        }
    }
}

/// First line of a source that is not the script it came from. It is not Lua:
/// the text does not compile until somebody takes the line out.
const NOT_EXACT: &str = "!! doctor_toolkit could not restore this script exactly; \
                         saving this text would change what the script does";

/// Decompiles a chunk to Lua source. Nothing checks that the source is the same
/// script: see [`round_trip`].
pub fn decompile(chunk: &Chunk) -> Decompiled {
    decompile_as(chunk, false)
}

/// Decompiles a chunk; `dead_values` is how to read a condition that decides
/// nothing: as an `if` without a body, or as the start of `c and nil or value`.
fn decompile_as(chunk: &Chunk, dead_values: bool) -> Decompiled {
    let float = chunk.number_size == 4;
    let mut errors = Vec::new();
    let mut printer = ast::Printer::new(float);
    match build::FnDec::new(&chunk.main, float, dead_values).and_then(|d| d.function()) {
        Ok(f) => printer.chunk(&f.body),
        Err(e) => errors.push(format!("main function: {e}")),
    }
    let mut source = printer.finish();
    // The first statement is usually below line 1 (the original had comments
    // there): name the script on the free first line.
    if source.starts_with('\n') {
        let name = String::from_utf8_lossy(chunk.main.source.as_deref().unwrap_or_default())
            .replace(['\n', '\r'], " ");
        source.insert_str(0, &format!("-- {name} (decompiled by doctor_toolkit)"));
    }
    if !errors.is_empty() {
        let mut text = String::new();
        for e in &errors {
            text.push_str(&format!("-- decompiler error: {e}\n"));
        }
        text.push_str("--[[ listing:\n");
        text.push_str(&super::opcodes::listing(&chunk.main).replace("]]", "] ]"));
        text.push_str("]]\n");
        source = format!("{NOT_EXACT}\n{text}");
    }
    Decompiled { source, errors }
}

/// Compares a recompiled chunk with the original.
pub fn compare(original: &Chunk, recompiled: &Chunk) -> Comparison {
    if original.to_bytes() == recompiled.to_bytes() {
        return Comparison::Identical;
    }
    if original.number_size != recompiled.number_size {
        return Comparison::Different("number size".into());
    }
    match compare_code(&original.main, &recompiled.main, "main") {
        Some(diff) => Comparison::Different(diff),
        None => Comparison::SameCode,
    }
}

fn compare_code(a: &Proto, b: &Proto, path: &str) -> Option<String> {
    if a.code != b.code {
        let pc = a
            .code
            .iter()
            .zip(&b.code)
            .position(|(x, y)| x != y)
            .unwrap_or(a.code.len().min(b.code.len()));
        return Some(format!(
            "{path}: code differs at instruction {} ({} vs {} instructions)",
            pc + 1,
            a.code.len(),
            b.code.len()
        ));
    }
    if !same_constants(&a.constants, &b.constants) {
        return Some(format!("{path}: constants differ"));
    }
    if (a.num_params, a.is_vararg, a.num_upvalues, a.max_stack)
        != (b.num_params, b.is_vararg, b.num_upvalues, b.max_stack)
    {
        return Some(format!("{path}: function header differs"));
    }
    if a.protos.len() != b.protos.len() {
        return Some(format!("{path}: number of functions differs"));
    }
    a.protos
        .iter()
        .zip(&b.protos)
        .enumerate()
        .find_map(|(i, (x, y))| compare_code(x, y, &format!("{path}.{i}")))
}

fn same_constants(a: &[Constant], b: &[Constant]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (Constant::Number(x), Constant::Number(y)) => x.to_bits() == y.to_bits(),
            _ => x == y,
        })
}

/// Result of decompiling a chunk and compiling the source again.
#[derive(Debug, Clone)]
pub struct RoundTrip {
    pub decompiled: Decompiled,
    /// The recompiled chunk, or the syntax error of the decompiled source.
    pub recompiled: Result<Chunk, super::CompileError>,
    pub comparison: Comparison,
}

impl RoundTrip {
    /// Why the decompiled source is not the same script; `None` when it is.
    pub fn problem(&self) -> Option<String> {
        match &self.comparison {
            Comparison::Identical | Comparison::SameCode => None,
            Comparison::Different(why) => Some(why.clone()),
        }
    }

    /// The source to show or write to a file. When it is not the same script,
    /// its first line says so and keeps it from compiling.
    pub fn text(&self) -> String {
        let source = &self.decompiled.source;
        match self.problem() {
            Some(why) if self.decompiled.errors.is_empty() => {
                format!(
                    "{NOT_EXACT}\n-- {}\n{source}",
                    why.replace(['\n', '\r'], " ")
                )
            }
            _ => source.clone(),
        }
    }
}

/// Decompiles `chunk`, compiles the source with the same chunk name and number
/// size, and compares the result with the original.
pub fn round_trip(chunk: &Chunk) -> RoundTrip {
    let first = round_trip_as(chunk, false);
    if first.problem().is_none() {
        return first;
    }
    let second = round_trip_as(chunk, true);
    match second.problem() {
        None => second,
        Some(_) => first,
    }
}

fn round_trip_as(chunk: &Chunk, dead_values: bool) -> RoundTrip {
    let decompiled = decompile_as(chunk, dead_values);
    let name = chunk.main.source.clone().unwrap_or_default();
    let recompiled = compile(decompiled.source.as_bytes(), &name, chunk.number_size);
    let comparison = match &recompiled {
        _ if !decompiled.errors.is_empty() => Comparison::Different(decompiled.errors[0].clone()),
        Ok(c) => compare(chunk, c),
        Err(e) => Comparison::Different(format!("decompiled source does not compile: {e}")),
    };
    RoundTrip {
        decompiled,
        recompiled,
        comparison,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trip(source: &str) -> RoundTrip {
        round_trip(&compile(source.as_bytes(), b"@mod.lua", 4).expect("compiles"))
    }

    #[test]
    fn constants_on_the_left_of_a_comparison_stay_there() {
        for source in [
            "if 0 < x then f() end",
            "if x > 0 then f() end",
            "if 1 <= x.y then f(1) end",
            "if x.y >= 1 then f(1) end",
            "local a = 0 < x and x < 10",
            "while \"a\" < f() do g(\"a\") end",
            "x = f(1) / a <= 1 or y",
            "x = f(-1) <= 1",
            "x = f(nil, c) * b > 0.5 or b == nil",
            "local x x = f() if x > 0 then y.x = 1 end",
            "while x > 0 do x = y.z end",
        ] {
            assert_exact(source);
        }
    }

    #[test]
    fn a_double_not_is_kept() {
        assert_exact("if not not x then f() end");
        assert_exact("local a = not not x");
        assert_exact("while not not x and y do f() end");
    }

    #[test]
    fn a_condition_that_decides_nothing_is_kept() {
        for source in [
            "local a = b and nil or c",
            "x = b and false or c",
            "f(1, b == 2 and nil or c.d)",
            "return b and nil or c()",
            "if b then end\nf(c)",
        ] {
            assert_exact(source);
        }
    }

    fn assert_exact(source: &str) {
        let rt = trip(source);
        assert_eq!(rt.problem(), None, "{source}\n---\n{}", rt.text());
    }

    /// What modders write and the game's own scripts do not have.
    #[test]
    fn values_with_and_or_are_kept() {
        assert_exact(
            r#"
local ok = false
local x = 2
ok = x == 1 or ok
print(ok)
local on, n = true, 1
on = n > 0 and on
ok = x or ok
ok = x and ok
ok = x == 1 and n == 2 or ok
ok = (x == 1 or n == 2) and ok
ok = x == 1 and n or ok
"#,
        );
        assert_exact(
            r#"
local h, a, b = 12, 1, 2
f(x ~= "a" and true or 0.25)
local x = a == 1 and true or b
x = a == 1 and false or b
x = a == 1 and nil or b
x = (a == 1 or false) and b
x = a and true or false
x = not a and true or nil
return h == 12 and true or false
"#,
        );
    }

    #[test]
    fn empty_scopes_and_loops_after_an_if() {
        assert_exact(
            r#"
local x = 1
if x then local t = {} end
local y = {}
if x then local t = 1 if y then local u = 2 end else local z = 3 end
local w = 4
do local k = {} end
for i = 1, 3 do local q = i end
while x do local q = {} end
repeat local q = {} until q
print(w)
"#,
        );
        assert_exact(
            r#"
if x == 1 and true or y then print(1) end
if x and false or y then print(2) else print(3) end
if a or true and b then print(4) end
while x == 1 and true or y do print(5) end
repeat print(6) until x == 1 and true or y
if a and b then print(4) end
while x do print(7) end
if a then print(4) else print(8) end
repeat print(1) if x then break end until y
while x do if a then print(1) else break end end
"#,
        );
    }

    /// Conditions were rebuilt by trying every split of every part again.
    #[test]
    fn long_conditions_take_polynomial_time() {
        let started = std::time::Instant::now();
        let ors: Vec<String> = (0..60).map(|i| format!("x == {i}")).collect();
        assert_exact(&format!("if {} then print(1) end", ors.join(" or ")));
        let mut nested = "z".to_owned();
        for i in 0..14 {
            nested = format!("(a{i} and ({nested}) or b{i})");
        }
        assert_exact(&format!(
            "local v = {nested}\nif {nested} then print(v) end"
        ));
        let elseifs: String = (1..60)
            .map(|i| format!("elseif x == {i} and y then f({i})\n"))
            .collect();
        assert_exact(&format!("if x == 0 then f(0)\n{elseifs}end"));
        assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    }

    /// A script that cannot be restored never becomes a source that compiles.
    #[test]
    fn a_failure_is_not_an_empty_script() {
        let mut chunk = compile(b"local x = f()\nif x then g() end", b"@mod.lua", 4).unwrap();
        // Another register in the test: no source makes this code.
        chunk.main.locals.clear();
        chunk.main.code[2] = chunk.main.code[2] & !0x3F | 0x3F;
        let rt = round_trip(&chunk);
        assert!(rt.problem().is_some());
        assert!(compile(rt.text().as_bytes(), b"@mod.lua", 4).is_err());
        // The code differs only: the text is there, marked.
        let mut rt = trip("print(1)");
        rt.comparison = Comparison::Different("main: code differs".into());
        assert!(rt.text().contains("print(1)"));
        assert!(compile(rt.text().as_bytes(), b"@mod.lua", 4).is_err());
    }
}
