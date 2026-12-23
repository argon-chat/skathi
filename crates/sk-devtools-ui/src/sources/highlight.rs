//! Colours for the code view: enough of JavaScript, CSS and component templates to tell a comment, a
//! string and a keyword apart. It never fails; what it does not know stays plain.

use sk_editor::Decoration;

pub const COMMENT: &str = "comment";
pub const STRING: &str = "string";
pub const NUMBER: &str = "number";
pub const KEYWORD: &str = "keyword";
pub const TAG: &str = "tag";
pub const ATTR: &str = "attr";

const KEYWORDS: &[&str] = &[
    "abstract",
    "any",
    "as",
    "async",
    "await",
    "boolean",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "keyof",
    "let",
    "never",
    "new",
    "null",
    "number",
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "satisfies",
    "static",
    "string",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "unknown",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
/// After one of these a slash starts a regular expression.
const BEFORE_REGEX: &[&str] = &["return", "typeof", "case", "in", "of", "do", "else", "void"];
const MAX_NESTING: usize = 32;

struct Pen<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
    out: Vec<(usize, usize, &'static str)>,
}

impl<'a> Pen<'a> {
    fn peek(&self, ahead: usize) -> u8 {
        self.bytes.get(self.at + ahead).copied().unwrap_or(0)
    }
    fn starts(&self, what: &str) -> bool {
        self.bytes[self.at..].starts_with(what.as_bytes())
    }
    fn mark(&mut self, from: usize, name: &'static str) {
        if from < self.at {
            self.out.push((from, self.at, name))
        }
    }
    /// Moves behind the next `what`, or to `end`.
    fn past(&mut self, what: &str, end: usize) {
        self.at = self.text[self.at..end]
            .find(what)
            .map_or(end, |i| self.at + i + what.len());
    }
    fn quoted(&mut self, end: usize, lines: bool) {
        let (from, quote) = (self.at, self.bytes[self.at]);
        self.at += 1;
        while self.at < end {
            match self.bytes[self.at] {
                b'\\' => self.at += 1,
                b'\n' if !lines => break,
                c if c == quote => {
                    self.at += 1;
                    break;
                }
                _ => {}
            }
            self.at += 1;
        }
        self.at = self.at.min(end);
        self.mark(from, STRING)
    }
    fn template(&mut self, end: usize, depth: usize) {
        let mut from = self.at;
        self.at += 1;
        while self.at < end {
            match self.bytes[self.at] {
                b'\\' => self.at += 2,
                b'`' => {
                    self.at += 1;
                    break;
                }
                b'$' if self.peek(1) == b'{' && depth < MAX_NESTING => {
                    self.mark(from, STRING);
                    self.at += 2;
                    self.script(end, true, depth + 1);
                    from = self.at;
                }
                _ => self.at += 1,
            }
        }
        self.at = self.at.min(end);
        self.mark(from, STRING)
    }
    fn word(&mut self, end: usize) -> &'a str {
        let from = self.at;
        while self.at < end
            && (self.bytes[self.at] >= 128
                || self.bytes[self.at].is_ascii_alphanumeric()
                || matches!(self.bytes[self.at], b'_' | b'$'))
        {
            self.at += 1
        }
        &self.text[from..self.at]
    }
    /// `nested`: ends behind the brace that closes the one before it.
    fn script(&mut self, end: usize, nested: bool, depth: usize) {
        let mut braces = 0;
        let mut regex = true;
        while self.at < end {
            let from = self.at;
            match self.bytes[self.at] {
                b'/' if self.peek(1) == b'/' => {
                    self.at = self.text[from..end].find('\n').map_or(end, |i| from + i);
                    self.mark(from, COMMENT);
                }
                b'/' if self.peek(1) == b'*' => {
                    self.past("*/", end);
                    self.mark(from, COMMENT);
                }
                b'/' if regex => {
                    let mut class = false;
                    self.at += 1;
                    while self.at < end {
                        match self.bytes[self.at] {
                            b'\\' => self.at += 1,
                            b'[' => class = true,
                            b']' => class = false,
                            b'/' if !class => break,
                            b'\n' => break,
                            _ => {}
                        }
                        self.at += 1;
                    }
                    self.at = (self.at + 1).min(end);
                    self.mark(from, STRING);
                    regex = false;
                }
                b'"' | b'\'' => {
                    self.quoted(end, false);
                    regex = false;
                }
                b'`' => {
                    self.template(end, depth);
                    regex = false;
                }
                b'{' => {
                    braces += 1;
                    self.at += 1;
                    regex = true;
                }
                b'}' => {
                    self.at += 1;
                    if nested && braces == 0 {
                        return;
                    }
                    braces -= 1;
                    regex = true;
                }
                b'0'..=b'9' => {
                    while self.at < end
                        && (self.bytes[self.at].is_ascii_alphanumeric()
                            || matches!(self.bytes[self.at], b'.' | b'_'))
                    {
                        self.at += 1
                    }
                    self.mark(from, NUMBER);
                    regex = false;
                }
                c if c >= 128 || c.is_ascii_alphabetic() || matches!(c, b'_' | b'$') => {
                    let member = from > 0 && self.bytes[from - 1] == b'.';
                    let word = self.word(end);
                    regex = BEFORE_REGEX.contains(&word);
                    if !member && KEYWORDS.binary_search(&word).is_ok() {
                        self.mark(from, KEYWORD)
                    }
                }
                c => {
                    self.at += 1;
                    if !c.is_ascii_whitespace() {
                        regex = !matches!(c, b')' | b']');
                    }
                }
            }
        }
    }
    fn css(&mut self, end: usize) {
        while self.at < end {
            let from = self.at;
            match self.bytes[self.at] {
                b'/' if self.peek(1) == b'*' => {
                    self.past("*/", end);
                    self.mark(from, COMMENT);
                }
                b'"' | b'\'' => self.quoted(end, false),
                b'@' => {
                    self.at += 1;
                    self.word(end);
                    self.mark(from, KEYWORD);
                }
                b'0'..=b'9' => {
                    while self.at < end
                        && (self.bytes[self.at].is_ascii_alphanumeric()
                            || matches!(self.bytes[self.at], b'.' | b'%'))
                    {
                        self.at += 1
                    }
                    self.mark(from, NUMBER);
                }
                c if c >= 128 || c.is_ascii_alphabetic() || matches!(c, b'_' | b'-') => {
                    while self.at < end
                        && (self.bytes[self.at] >= 128
                            || self.bytes[self.at].is_ascii_alphanumeric()
                            || matches!(self.bytes[self.at], b'_' | b'-'))
                    {
                        self.at += 1
                    }
                }
                _ => self.at += 1,
            }
        }
    }
    fn tag_name(&mut self, end: usize) -> &'a str {
        let from = self.at;
        while self.at < end
            && !self.bytes[self.at].is_ascii_whitespace()
            && !matches!(self.bytes[self.at], b'>' | b'/' | b'=' | b'"' | b'\'')
        {
            self.at += 1
        }
        &self.text[from..self.at]
    }
    fn markup(&mut self, end: usize) {
        while self.at < end {
            let from = self.at;
            if self.starts("<!--") {
                self.past("-->", end);
                self.mark(from, COMMENT);
            } else if self.bytes[from] == b'<'
                && (self.peek(1).is_ascii_alphabetic() || self.peek(1) == b'/')
            {
                self.at += if self.peek(1) == b'/' { 2 } else { 1 };
                let name = self.tag_name(end).to_ascii_lowercase();
                self.mark(from, TAG);
                self.attributes(end);
                if self.bytes[from + 1] == b'/' || !matches!(&*name, "script" | "style") {
                    continue;
                }
                let close = format!("</{name}");
                let inner = self.text[self.at..end]
                    .find(&close)
                    .map_or(end, |i| self.at + i);
                if name == "script" {
                    self.script(inner, false, 0)
                } else {
                    self.css(inner)
                }
                self.at = inner;
            } else if self.bytes[from] == b'{' {
                self.at += 1;
                self.script(end, true, 1);
            } else {
                self.at += 1
            }
        }
    }
    fn attributes(&mut self, end: usize) {
        while self.at < end {
            let from = self.at;
            match self.bytes[self.at] {
                b'>' => {
                    self.at += 1;
                    return self.mark(from, TAG);
                }
                b'"' | b'\'' => self.quoted(end, true),
                b'{' => {
                    self.at += 1;
                    self.script(end, true, 1);
                }
                c if c.is_ascii_whitespace() || matches!(c, b'=' | b'/') => self.at += 1,
                _ => {
                    self.tag_name(end);
                    self.mark(from, ATTR);
                }
            }
        }
    }
}

/// The coloured parts of `text`, in UTF-16 positions. `name` tells the language.
pub fn highlight(name: &str, text: &str) -> Vec<Decoration> {
    let mut pen = Pen {
        text,
        bytes: text.as_bytes(),
        at: 0,
        out: vec![],
    };
    let end = text.len();
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "vue" | "svelte" | "html" => pen.markup(end),
        "css" | "scss" | "less" | "pcss" => pen.css(end),
        _ => pen.script(end, false, 0),
    }
    let (mut byte, mut unit) = (0, 0);
    let mut to16 = |to: usize| {
        // A backslash before a wide character can end a part inside of it.
        let to = text.ceil_char_boundary(to);
        unit += text[byte..to].chars().map(char::len_utf16).sum::<usize>();
        byte = to;
        unit
    };
    pen.out
        .iter()
        .map(|&(from, to, name)| Decoration {
            from: to16(from),
            to: to16(to),
            name: name.into(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(name: &str, text: &str) -> Vec<(String, String)> {
        let units: Vec<u16> = text.encode_utf16().collect();
        highlight(name, text)
            .into_iter()
            .map(|d| (String::from_utf16_lossy(&units[d.from..d.to]), d.name))
            .collect()
    }
    fn of(all: &[(String, String)], name: &str) -> Vec<String> {
        let mut named = all.to_vec();
        named.retain(|(_, n)| n == name);
        named.into_iter().map(|(text, _)| text).collect()
    }

    #[test]
    fn a_slash_divides_or_starts_a_pattern_and_templates_nest() {
        let all = parts(
            "a.ts",
            "const é = 'ß😀' + `a${f(`b${1}`)}c`; // tail\nx = a / 2 / b; y = /[/\"]+/g.test(o.type)",
        );
        assert_eq!(of(&all, KEYWORD), ["const"]);
        assert_eq!(
            of(&all, STRING),
            ["'ß😀'", "`a", "`b", "`", "c`", "/[/\"]+/"]
        );
        assert_eq!(of(&all, NUMBER), ["1", "2"]);
        assert_eq!(of(&all, COMMENT), ["// tail"]);
    }

    #[test]
    fn a_component_has_each_language_in_its_part() {
        let all = parts(
            "A.vue",
            "<script setup>\nlet a = '<p>';\n</script>\n<template>\n<p :b=\"a\n\">{{ a ? 1 : 2 }}</p><!-- c -->\n</template>\n<style>\n.let { top: 3px }\n</style>",
        );
        assert_eq!(of(&all, KEYWORD), ["let"]);
        assert_eq!(of(&all, STRING), ["'<p>'", "\"a\n\""]);
        assert_eq!(of(&all, NUMBER), ["1", "2", "3px"]);
        assert_eq!(of(&all, ATTR), ["setup", ":b"]);
        assert_eq!(of(&all, COMMENT), ["<!-- c -->"]);
    }

    #[test]
    fn unfinished_code_ends_at_its_end() {
        for text in [
            "'\\", "`${", "`\\", "/*", "<p a=\"", "<", "<!--", "/\\😀", "\"\\😀", "}{}}",
        ] {
            highlight("a.ts", text);
            highlight("a.vue", text);
            highlight("a.css", text);
        }
    }
}
