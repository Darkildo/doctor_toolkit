//! Lua 5.0 patterns (`string.find`, `gfind`, `gsub`), as `lstrlib.c` matches
//! them: classes, sets, `*`, `+`, `-`, `?`, captures, positions, `%1`, `%b`
//! and `%f`.

const ESC: u8 = b'%';
const MAX_CAPTURES: usize = 32;
/// Nested matches: `lstrlib` recurses too, on the stack of the game.
const MAX_DEPTH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Len {
    Open,
    Position,
    Closed(usize),
}

/// A part of the subject a pattern captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    Text(Vec<u8>),
    /// `()`: a position, from 1.
    Position(usize),
}

/// Matches one pattern against one string.
pub struct Matcher<'a> {
    s: &'a [u8],
    p: &'a [u8],
    captures: Vec<(usize, Len)>,
    depth: usize,
    /// Work done, for the limits of the VM.
    pub steps: u64,
    limit: u64,
}

type Res<T> = Result<T, String>;

impl<'a> Matcher<'a> {
    /// `limit` — after how many steps matching fails.
    pub fn new(s: &'a [u8], p: &'a [u8], limit: u64) -> Self {
        Self {
            s,
            p,
            captures: Vec::new(),
            depth: 0,
            steps: 0,
            limit,
        }
    }

    /// The first match at or after `from`: its range.
    pub fn find(&mut self, from: usize) -> Res<Option<(usize, usize)>> {
        let anchor = self.p.first() == Some(&b'^');
        let mut at = from;
        loop {
            self.captures.clear();
            if let Some(end) = self.matches(at, usize::from(anchor))? {
                return Ok(Some((at, end)));
            }
            at += 1;
            if at > self.s.len() || anchor {
                return Ok(None);
            }
        }
    }

    /// What the last match captured.
    pub fn captures(&self) -> Res<Vec<Capture>> {
        self.captures
            .iter()
            .map(|&(at, len)| match len {
                Len::Open => Err("unfinished capture".into()),
                Len::Position => Ok(Capture::Position(at + 1)),
                Len::Closed(n) => Ok(Capture::Text(self.s[at..at + n].to_vec())),
            })
            .collect()
    }

    /// End of the pattern item that starts at `p`.
    fn item_end(&self, p: usize) -> Res<usize> {
        let c = self.p[p];
        let mut p = p + 1;
        if c == ESC {
            return if p < self.p.len() {
                Ok(p + 1)
            } else {
                Err("malformed pattern (ends with `%')".into())
            };
        }
        if c == b'[' {
            if self.p.get(p) == Some(&b'^') {
                p += 1;
            }
            // The first `]` is a member of the set.
            loop {
                let Some(&c) = self.p.get(p) else {
                    return Err("malformed pattern (missing `]')".into());
                };
                p += 1;
                if c == ESC && p < self.p.len() {
                    p += 1;
                }
                if self.p.get(p) == Some(&b']') {
                    return Ok(p + 1);
                }
            }
        }
        Ok(p)
    }

    /// Whether the item `p..end` takes the character `c`.
    fn takes(&self, c: u8, p: usize, end: usize) -> bool {
        match self.p[p] {
            b'.' => true,
            ESC => class(c, self.p[p + 1]),
            b'[' => self.in_set(c, p, end - 1),
            x => x == c,
        }
    }

    /// The set `[...]`: `p` — its `[`, `close` — its `]`.
    fn in_set(&self, c: u8, p: usize, close: usize) -> bool {
        let mut p = p + 1;
        let mut found = true;
        if self.p.get(p) == Some(&b'^') {
            found = false;
            p += 1;
        }
        while p < close {
            if self.p[p] == ESC && p + 1 < close {
                if class(c, self.p[p + 1]) {
                    return found;
                }
                p += 2;
            } else if self.p[p + 1] == b'-' && p + 2 < close {
                if (self.p[p]..=self.p[p + 2]).contains(&c) {
                    return found;
                }
                p += 3;
            } else {
                if self.p[p] == c {
                    return found;
                }
                p += 1;
            }
        }
        !found
    }

    fn work(&mut self, n: usize) -> Res<()> {
        self.steps += n as u64;
        if self.steps > self.limit {
            return Err("the pattern takes too long to match".into());
        }
        Ok(())
    }

    fn matches(&mut self, s: usize, p: usize) -> Res<Option<usize>> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("pattern too complex".into());
        }
        let r = self.match_here(s, p);
        self.depth -= 1;
        r
    }

    fn match_here(&mut self, mut s: usize, mut p: usize) -> Res<Option<usize>> {
        loop {
            self.work(1)?;
            let Some(&c) = self.p.get(p) else {
                return Ok(Some(s));
            };
            match (c, self.p.get(p + 1)) {
                (b'(', Some(b')')) => return self.capture(s, p + 2, Len::Position),
                (b'(', _) => return self.capture(s, p + 1, Len::Open),
                (b')', _) => {
                    let Some(k) = self.captures.iter().rposition(|c| c.1 == Len::Open) else {
                        return Err("invalid pattern capture".into());
                    };
                    self.captures[k].1 = Len::Closed(s - self.captures[k].0);
                    let r = self.matches(s, p + 1)?;
                    if r.is_none() {
                        self.captures[k].1 = Len::Open;
                    }
                    return Ok(r);
                }
                (b'$', None) => return Ok((s == self.s.len()).then_some(s)),
                (ESC, Some(b'b')) => {
                    let (Some(&open), Some(&close)) = (self.p.get(p + 2), self.p.get(p + 3)) else {
                        return Err("unbalanced pattern".into());
                    };
                    match self.balanced(s, open, close)? {
                        Some(end) => {
                            s = end;
                            p += 4;
                            continue;
                        }
                        None => return Ok(None),
                    }
                }
                (ESC, Some(b'f')) => {
                    p += 2;
                    if self.p.get(p) != Some(&b'[') {
                        return Err("missing `[' after `%f' in pattern".into());
                    }
                    let end = self.item_end(p)?;
                    let before = if s == 0 { 0 } else { self.s[s - 1] };
                    let here = self.s.get(s).copied().unwrap_or(0);
                    if self.in_set(before, p, end - 1) || !self.in_set(here, p, end - 1) {
                        return Ok(None);
                    }
                    p = end;
                    continue;
                }
                (ESC, Some(&d)) if d.is_ascii_digit() => {
                    let k = (d as usize).wrapping_sub(b'1' as usize);
                    let Some(&(at, Len::Closed(n))) = self.captures.get(k) else {
                        return Err("invalid capture index".into());
                    };
                    self.work(n / 16)?;
                    if !self.s[s..].starts_with(&self.s[at..at + n]) {
                        return Ok(None);
                    }
                    s += n;
                    p += 2;
                    continue;
                }
                _ => {}
            }
            let end = self.item_end(p)?;
            let one = self.s.get(s).is_some_and(|&c| self.takes(c, p, end));
            match self.p.get(end) {
                Some(b'?') => {
                    if one && let Some(r) = self.matches(s + 1, end + 1)? {
                        return Ok(Some(r));
                    }
                    p = end + 1;
                }
                Some(b'*') => return self.most(s, p, end, 0),
                Some(b'+') => return self.most(s, p, end, 1),
                Some(b'-') => {
                    // As few as possible.
                    loop {
                        if let Some(r) = self.matches(s, end + 1)? {
                            return Ok(Some(r));
                        }
                        if !self.s.get(s).is_some_and(|&c| self.takes(c, p, end)) {
                            return Ok(None);
                        }
                        s += 1;
                    }
                }
                _ => {
                    if !one {
                        return Ok(None);
                    }
                    s += 1;
                    p = end;
                }
            }
        }
    }

    /// As many of the item as possible, at least `least`.
    fn most(&mut self, s: usize, p: usize, end: usize, least: usize) -> Res<Option<usize>> {
        let mut n = 0;
        while self.s.get(s + n).is_some_and(|&c| self.takes(c, p, end)) {
            n += 1;
        }
        self.work(n / 4)?;
        loop {
            if n < least {
                return Ok(None);
            }
            if let Some(r) = self.matches(s + n, end + 1)? {
                return Ok(Some(r));
            }
            if n == 0 {
                return Ok(None);
            }
            n -= 1;
        }
    }

    fn capture(&mut self, s: usize, p: usize, len: Len) -> Res<Option<usize>> {
        if self.captures.len() >= MAX_CAPTURES {
            return Err("too many captures".into());
        }
        self.captures.push((s, len));
        let level = self.captures.len();
        let r = self.matches(s, p)?;
        if r.is_none() {
            self.captures.truncate(level - 1);
        }
        Ok(r)
    }

    fn balanced(&mut self, s: usize, open: u8, close: u8) -> Res<Option<usize>> {
        if self.s.get(s) != Some(&open) {
            return Ok(None);
        }
        let mut depth = 1usize;
        for (k, &c) in self.s[s + 1..].iter().enumerate() {
            if c == close {
                depth -= 1;
                if depth == 0 {
                    self.work(k / 4)?;
                    return Ok(Some(s + k + 2));
                }
            } else if c == open {
                depth += 1;
            }
        }
        self.work((self.s.len() - s) / 4)?;
        Ok(None)
    }
}

fn class(c: u8, k: u8) -> bool {
    let r = match k.to_ascii_lowercase() {
        b'a' => c.is_ascii_alphabetic(),
        b'c' => c.is_ascii_control(),
        b'd' => c.is_ascii_digit(),
        b'l' => c.is_ascii_lowercase(),
        b'p' => c.is_ascii_punctuation(),
        b's' => c.is_ascii_whitespace() || c == 0x0B,
        b'u' => c.is_ascii_uppercase(),
        b'w' => c.is_ascii_alphanumeric(),
        b'x' => c.is_ascii_hexdigit(),
        b'z' => c == 0,
        _ => return c == k,
    };
    if k.is_ascii_uppercase() { !r } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(s: &str, p: &str) -> Option<(usize, usize, Vec<Capture>)> {
        let mut m = Matcher::new(s.as_bytes(), p.as_bytes(), 1_000_000);
        let (a, b) = m.find(0).expect("a pattern")?;
        Some((a, b, m.captures().expect("captures")))
    }

    fn text(s: &str) -> Capture {
        Capture::Text(s.as_bytes().to_vec())
    }

    #[test]
    fn patterns_match_as_in_lua() {
        assert_eq!(find("abc 123", "(%d+)"), Some((4, 7, vec![text("123")])));
        assert_eq!(
            find("key = value", "^(%w+)%s*=%s*(%w+)$"),
            Some((0, 11, vec![text("key"), text("value")]))
        );
        assert_eq!(find("aXbXc", "a.-X"), Some((0, 2, vec![])));
        assert_eq!(find("aXbXc", "a.*X"), Some((0, 4, vec![])));
        assert_eq!(find("f(a(b)c)d", "%b()"), Some((1, 8, vec![])));
        assert_eq!(
            find("ab", "()b()").unwrap().2,
            [Capture::Position(2), Capture::Position(3)]
        );
        assert_eq!(find("x]y", "[]]"), Some((1, 2, vec![])));
        assert_eq!(find("a-b", "[a%-]+"), Some((0, 2, vec![])));
        assert_eq!(
            find("say 'hi' \"no\"", "(['\"])(.-)%1").unwrap().2[1],
            text("hi")
        );
        assert_eq!(
            find("THE (quick) fox", "%f[%a]%a+%f[%A]"),
            Some((0, 3, vec![]))
        );
        assert_eq!(find("colour", "colou?r"), Some((0, 6, vec![])));
        assert_eq!(find("abc", "^b"), None);
        assert_eq!(find("", ".*"), Some((0, 0, vec![])));
    }

    /// Bad patterns are errors, never panics, and a slow one stops.
    #[test]
    fn bad_patterns_are_errors() {
        for p in [
            "%", "[a", "[", "[]", "[^", "(a", "a)", "%b(", "%f", "%1", "[%", "[a-", "%0",
        ] {
            let mut m = Matcher::new(b"a(b)", p.as_bytes(), 1000);
            let r = m.find(0).and_then(|_| m.captures());
            assert!(r.is_err(), "{p}: {r:?}");
        }
        let s = vec![b'a'; 3000];
        let mut m = Matcher::new(&s, b".-.-.-.-b", 100_000);
        assert!(m.find(0).is_err());
    }
}
