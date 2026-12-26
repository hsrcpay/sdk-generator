//! `pattern` rules for every target language.
//!
//! An OpenAPI `pattern` is an ECMAScript regular expression. The other languages read some of it differently (`$` also
//! matches before a final newline, `\d` matches every Unicode digit) or not at all (lookahead in RE2). [`translate`]
//! rewrites a pattern so it accepts the same text in the target, and fails when the target cannot express it.

use std::collections::BTreeMap;

use anyhow::{Result, bail};

use crate::ir::{Api, Role};

/// The regular expression engine of a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// JavaScript `RegExp`.
    EcmaScript,
    /// The `regex-lite` crate.
    Rust,
    /// Python `re`.
    Python,
    /// Go `regexp` (RE2).
    Go,
    /// PHP `preg_*` (PCRE2) with the `u` modifier.
    Php,
    /// `java.util.regex`.
    Java,
}

impl Dialect {
    fn name(self) -> &'static str {
        match self {
            Self::EcmaScript => "JavaScript",
            Self::Rust => "Rust (regex-lite)",
            Self::Python => "Python (re)",
            Self::Go => "Go (regexp)",
            Self::Php => "PHP (PCRE)",
            Self::Java => "Java (java.util.regex)",
        }
    }

    /// Finite automata: no lookaround and no backreferences.
    fn is_automaton(self) -> bool {
        matches!(self, Self::Rust | Self::Go)
    }

    /// Highest count of a `{n,m}` repeat.
    fn max_repeat(self) -> u64 {
        match self {
            Self::Go => 1000,
            Self::Php => 65_535,
            _ => i32::MAX as u64,
        }
    }

    /// An escape for a character that has no plain spelling.
    fn code_point(self, code: u32) -> String {
        match self {
            Self::EcmaScript | Self::Python if code > 0xffff => {
                char::from_u32(code).map(String::from).unwrap_or_default()
            }
            Self::EcmaScript | Self::Python => format!("\\u{code:04x}"),
            _ => format!("\\x{{{code:x}}}"),
        }
    }
}

/// The patterns of every request field, translated for a target: the pattern of the document to the target's own.
/// Fails with every field whose pattern the target cannot express.
pub fn request_patterns(api: &Api, dialect: Dialect) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut problems = Vec::new();
    for model in api.models.values().filter(|m| m.role == Role::Input) {
        for field in &model.fields {
            let Some(pattern) = &field.constraints.pattern else { continue };
            match translate(pattern, dialect) {
                Ok(translated) => {
                    out.insert(pattern.clone(), translated);
                }
                Err(error) => problems.push(format!("{}.{}: {error}", model.name, field.name)),
            }
        }
    }
    if !problems.is_empty() {
        bail!("patterns that cannot be checked in {}:\n  {}", dialect.name(), problems.join("\n  "));
    }
    Ok(out)
}

/// Rewrites an ECMAScript pattern for `dialect`.
pub fn translate(pattern: &str, dialect: Dialect) -> Result<String> {
    let mut scanner =
        Scanner { chars: pattern.chars().collect(), at: 0, dialect, out: String::with_capacity(pattern.len()) };
    let translated = scanner.run().and_then(|()| match dialect {
        // JavaScript reads the pattern as written; the scan only checked it.
        Dialect::EcmaScript => Ok(pattern.to_owned()),
        Dialect::Rust => match regex_lite::Regex::new(&scanner.out) {
            Ok(_) => Ok(scanner.out),
            Err(error) => bail!("{error}"),
        },
        _ => Ok(scanner.out),
    });
    translated.map_err(|error| anyhow::anyhow!("pattern {pattern}: {error}"))
}

const DIGIT: &[(u32, u32)] = &[(0x30, 0x39)];
const WORD: &[(u32, u32)] = &[(0x41, 0x5a), (0x61, 0x7a), (0x30, 0x39), (0x5f, 0x5f)];
const SPACE: &[(u32, u32)] = &[
    (0x09, 0x0d),
    (0x20, 0x20),
    (0xa0, 0xa0),
    (0x1680, 0x1680),
    (0x2000, 0x200a),
    (0x2028, 0x2029),
    (0x202f, 0x202f),
    (0x205f, 0x205f),
    (0x3000, 0x3000),
    (0xfeff, 0xfeff),
];
/// What `.` does not match.
const LINE_END: &[(u32, u32)] = &[(0x0a, 0x0a), (0x0d, 0x0d), (0x2028, 0x2029)];

enum Escape {
    Char(char),
    /// `\d`, `\w`, `\s`; `true` for the negated form.
    Set(&'static [(u32, u32)], bool),
}

struct Scanner {
    chars: Vec<char>,
    at: usize,
    dialect: Dialect,
    out: String,
}

impl Scanner {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    /// Skips `text` when it comes next.
    fn eat(&mut self, text: &str) -> bool {
        let found = text.chars().enumerate().all(|(i, c)| self.chars.get(self.at + i) == Some(&c));
        if found {
            self.at += text.chars().count();
        }
        found
    }

    fn run(&mut self) -> Result<()> {
        // Largest repeat product of the open groups: Go also limits nested repeats.
        let mut groups: Vec<(u64, bool)> = Vec::new();
        let mut inner = 1u64;
        // Repeat product of the last atom; `None` when there is nothing to repeat.
        let mut atom: Option<u64> = None;
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '^' => {
                    self.out.push('^');
                    atom = None;
                }
                '$' => {
                    self.out.push_str(match self.dialect {
                        Dialect::Python => "\\Z",
                        Dialect::Php | Dialect::Java => "\\z",
                        _ => "$",
                    });
                    atom = None;
                }
                '|' => {
                    self.out.push('|');
                    atom = None;
                }
                '(' => {
                    let repeatable = self.group()?;
                    groups.push((inner, repeatable));
                    inner = 1;
                    atom = None;
                }
                ')' => {
                    let Some((outer, repeatable)) = groups.pop() else { bail!("unmatched `)`") };
                    self.out.push(')');
                    atom = repeatable.then_some(inner);
                    inner = inner.max(outer);
                }
                '*' | '+' | '?' => {
                    let Some(count) = atom.take() else { bail!("nothing to repeat before `{c}`") };
                    self.out.push(c);
                    self.lazy();
                    inner = inner.max(count);
                }
                '{' => match self.bounds()? {
                    Some((text, count)) => {
                        let Some(repeated) = atom.take() else { bail!("nothing to repeat before `{text}`") };
                        let product = repeated.saturating_mul(count.max(1));
                        if product > self.dialect.max_repeat() {
                            bail!("`{text}` repeats more than {} times", self.dialect.max_repeat());
                        }
                        self.out.push_str(&text);
                        self.lazy();
                        inner = inner.max(product);
                    }
                    None => {
                        self.literal('{');
                        atom = Some(1);
                    }
                },
                '[' => {
                    self.class()?;
                    atom = Some(1);
                }
                '.' => {
                    self.set(LINE_END, true);
                    atom = Some(1);
                }
                '\\' => atom = self.escape_outside_class()?,
                other => {
                    self.literal(other);
                    atom = Some(1);
                }
            }
        }
        if !groups.is_empty() {
            bail!("unclosed `(`");
        }
        Ok(())
    }

    /// The opening of a group, after `(`. Returns whether the group can be repeated.
    fn group(&mut self) -> Result<bool> {
        if self.eat("?:") {
            self.out.push_str("(?:");
            return Ok(true);
        }
        for (text, name) in [("?=", "lookahead"), ("?!", "lookahead"), ("?<=", "lookbehind"), ("?<!", "lookbehind")] {
            if self.eat(text) {
                // Lookbehind has its own length rules in every other engine.
                if self.dialect.is_automaton() || (name == "lookbehind" && self.dialect != Dialect::EcmaScript) {
                    bail!("{name} `({text}` is not supported");
                }
                self.out.push_str(&format!("({text}"));
                return Ok(false);
            }
        }
        if self.eat("?<") {
            // Without backreferences the name of a group does not matter.
            while let Some(c) = self.peek() {
                self.at += 1;
                if c == '>' {
                    self.out.push('(');
                    return Ok(true);
                }
            }
            bail!("unclosed group name");
        }
        if self.peek() == Some('?') {
            bail!("group modifiers `(?` are not supported");
        }
        self.out.push('(');
        Ok(true)
    }

    fn lazy(&mut self) {
        if self.eat("?") {
            self.out.push('?');
        }
    }

    /// `{n}`, `{n,}` or `{n,m}` after `{`, with its highest count. `None` when the brace is a plain character.
    fn bounds(&mut self) -> Result<Option<(String, u64)>> {
        let Some(length) = self.chars[self.at..].iter().position(|c| *c == '}') else { return Ok(None) };
        let body: String = self.chars[self.at..self.at + length].iter().collect();
        let (low, high) = body.split_once(',').unwrap_or((&body, &body));
        let digits = |text: &str| text.chars().all(|c| c.is_ascii_digit());
        if low.is_empty() || !digits(low) || !digits(high) {
            return Ok(None);
        }
        let low: u64 = low.parse().unwrap_or(u64::MAX);
        let high: u64 = if high.is_empty() { low } else { high.parse().unwrap_or(u64::MAX) };
        if high < low {
            bail!("`{{{body}}}` is out of order");
        }
        self.at += length + 1;
        Ok(Some((format!("{{{body}}}"), high)))
    }

    fn escape_outside_class(&mut self) -> Result<Option<u64>> {
        match self.peek() {
            Some(c @ ('b' | 'B')) => {
                // Word boundaries follow ASCII words here and Unicode words in the other engines.
                if !matches!(self.dialect, Dialect::EcmaScript | Dialect::Rust | Dialect::Go) {
                    bail!("`\\{c}` is not supported");
                }
                self.at += 1;
                self.out.push_str(&format!("\\{c}"));
                return Ok(None);
            }
            Some(c @ ('1'..='9' | 'k')) => {
                if self.dialect != Dialect::EcmaScript {
                    bail!("backreference `\\{c}` is not supported");
                }
                self.at += 1;
                return Ok(Some(1));
            }
            _ => {}
        }
        match self.escape()? {
            Escape::Char(c) => self.literal(c),
            Escape::Set(ranges, negated) => self.set(ranges, negated),
        }
        Ok(Some(1))
    }

    /// One escape, after the backslash.
    fn escape(&mut self) -> Result<Escape> {
        let Some(c) = self.peek() else { bail!("ends with a backslash") };
        self.at += 1;
        Ok(match c {
            'd' | 'D' => Escape::Set(DIGIT, c == 'D'),
            'w' | 'W' => Escape::Set(WORD, c == 'W'),
            's' | 'S' => Escape::Set(SPACE, c == 'S'),
            't' => Escape::Char('\t'),
            'n' => Escape::Char('\n'),
            'r' => Escape::Char('\r'),
            'v' => Escape::Char('\u{b}'),
            'f' => Escape::Char('\u{c}'),
            '0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => Escape::Char('\0'),
            'x' => Escape::Char(self.hex(2)?),
            'u' => Escape::Char(self.hex(4)?),
            c if c.is_alphanumeric() => bail!("`\\{c}` is not supported"),
            c => Escape::Char(c),
        })
    }

    fn hex(&mut self, digits: usize) -> Result<char> {
        let text: String = self.chars.iter().skip(self.at).take(digits).collect();
        let code = (text.len() == digits && text.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(&text, 16).ok())
            .flatten();
        let Some(c) = code.and_then(char::from_u32) else {
            bail!("needs {digits} hex digits of a character: `{text}`")
        };
        self.at += digits;
        Ok(c)
    }

    /// A character class, after `[`.
    fn class(&mut self) -> Result<()> {
        self.out.push('[');
        if self.eat("^") {
            self.out.push('^');
        }
        if self.peek() == Some(']') {
            bail!("an empty class is not supported");
        }
        loop {
            match self.class_atom()? {
                None => break,
                Some(Escape::Set(ranges, negated)) => {
                    if negated {
                        bail!("a negated set such as `\\D` inside a class is not supported");
                    }
                    self.ranges(ranges);
                }
                Some(Escape::Char(low)) => {
                    let mark = self.at;
                    // `a-z` is a range; a `-` before `]` or before a set is a plain character.
                    if self.eat("-")
                        && self.peek() != Some(']')
                        && let Some(Escape::Char(high)) = self.class_atom()?
                    {
                        if high < low {
                            bail!("the range `{low}-{high}` is out of order");
                        }
                        self.class_literal(low);
                        self.out.push('-');
                        self.class_literal(high);
                    } else {
                        self.at = mark;
                        self.class_literal(low);
                    }
                }
            }
        }
        self.out.push(']');
        Ok(())
    }

    /// The next member of a class; `None` at its end.
    fn class_atom(&mut self) -> Result<Option<Escape>> {
        let Some(c) = self.peek() else { bail!("unclosed `[`") };
        self.at += 1;
        match c {
            ']' => Ok(None),
            '\\' => self.escape().map(Some),
            c => Ok(Some(Escape::Char(c))),
        }
    }

    fn set(&mut self, ranges: &[(u32, u32)], negated: bool) {
        self.out.push_str(if negated { "[^" } else { "[" });
        self.ranges(ranges);
        self.out.push(']');
    }

    fn ranges(&mut self, ranges: &[(u32, u32)]) {
        for (low, high) in ranges {
            let [low, high] = [low, high].map(|code| char::from_u32(*code).expect("a character"));
            self.class_literal(low);
            if high != low {
                self.out.push('-');
                self.class_literal(high);
            }
        }
    }

    fn literal(&mut self, c: char) {
        self.character(c, "\\.+*?()|[]{}^$");
    }

    /// `[`, `&`, `~` and `|` start set operations in some engines.
    fn class_literal(&mut self, c: char) {
        self.character(c, "\\[]^-&~|");
    }

    fn character(&mut self, c: char, special: &str) {
        if special.contains(c) {
            self.out.push('\\');
            self.out.push(c);
        } else if c.is_ascii_graphic() || c == ' ' || c.is_alphanumeric() {
            self.out.push(c);
        } else {
            self.out.push_str(&self.dialect.code_point(c as u32));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Dialect; 6] =
        [Dialect::EcmaScript, Dialect::Rust, Dialect::Python, Dialect::Go, Dialect::Php, Dialect::Java];

    #[test]
    fn digits_and_the_end_of_the_text_mean_the_same_everywhere() {
        let bin = |dialect| translate(r"^\d{6,8}$", dialect).unwrap();
        assert_eq!(bin(Dialect::EcmaScript), r"^\d{6,8}$");
        assert_eq!(bin(Dialect::Rust), "^[0-9]{6,8}$");
        assert_eq!(bin(Dialect::Go), "^[0-9]{6,8}$");
        assert_eq!(bin(Dialect::Python), r"^[0-9]{6,8}\Z");
        assert_eq!(bin(Dialect::Php), r"^[0-9]{6,8}\z");
        assert_eq!(bin(Dialect::Java), r"^[0-9]{6,8}\z");
    }

    #[test]
    fn classes_and_literals_are_escaped() {
        let java = |pattern| translate(pattern, Dialect::Java).unwrap();
        assert_eq!(java(r"[a-z0-9_.-]"), r"[a-z0-9_.\-]");
        assert_eq!(java(r"[\w-.]"), r"[A-Za-z0-9_\-.]");
        assert_eq!(java(r"[[&&~]"), r"[\[\&\&\~]");
        assert_eq!(java(r"a\/b\-c{,5}"), r"a/b-c\{,5\}");
        assert_eq!(java(r"\u00e9\x41\v"), r"éA\x{b}");
        assert_eq!(translate(r"\v", Dialect::Python).unwrap(), r"\u000b");
        assert_eq!(java("(?<year>.)"), r"([^\x{a}\x{d}\x{2028}-\x{2029}])");
    }

    #[test]
    fn a_translated_pattern_matches_what_the_original_matches() {
        let matches = |pattern: &str, text: &str| {
            regex_lite::Regex::new(&translate(pattern, Dialect::Rust).unwrap()).unwrap().is_match(text)
        };
        assert!(matches(r"^[\s\d]+$", "1\u{a0}2"));
        assert!(!matches(r"^\S+$", "a\u{3000}b"));
        assert!(!matches(r"^\d+$", "\u{663}"));
        assert!(!matches(r"^\d+$", "1\n"));
        assert!(!matches("^.$", "\r"));
        assert!(matches(r"^[a\-&~|[]+$", "a-&~|["));
        assert!(matches(r"^(\d{3,4})?$", ""));
    }

    #[test]
    fn a_pattern_the_target_cannot_express_is_an_error() {
        let fails = |pattern: &str, dialect| translate(pattern, dialect).unwrap_err().to_string();
        assert!(fails("^(?=a)", Dialect::Go).contains("lookahead `(?=` is not supported"));
        assert!(fails("^(?!a)", Dialect::Rust).contains("pattern ^(?!a): lookahead"));
        assert!(translate("^(?!a)b", Dialect::Python).is_ok());
        assert!(fails("(?<!a)b", Dialect::Java).contains("lookbehind"));
        assert!(fails(r"(a)\1", Dialect::Php).contains("backreference"));
        assert!(fails("(a{100}){100}", Dialect::Go).contains("more than 1000 times"));
        assert!(translate("(a{10}){10}", Dialect::Go).is_ok());
        assert!(fails(r"\bcat", Dialect::Python).contains(r"`\b`"));
        for dialect in ALL {
            for pattern in ["(a", "a)", "[a", "*a", "a**", "[z-a]", "a{3,2}", r"\p{L}", "a\\", "(?i:a)", "[]"] {
                assert!(translate(pattern, dialect).is_err(), "{pattern} in {dialect:?}");
            }
        }
    }
}
