//! Lines of a source file in the code made from it: where the engine can stop for one, and where it
//! went when the file was edited. Everything counts from 0.

use super::maps::{Map, Origin};
use std::collections::{BTreeMap, BTreeSet};

/// A place in the code the app runs.
pub(super) type Generated = (u32, u32);

/// One script and the places where the engine can stop in it.
pub(super) struct Code {
    /// UTF-16, as the engine and the maps count columns.
    text: Vec<u16>,
    starts: Vec<usize>,
    /// In order.
    stops: Vec<Generated>,
}

/// The origin of a statement a person wrote. The compiler's own statements have none: nothing maps
/// to exactly where they begin.
pub(super) fn written(map: &Map, (line, column): Generated) -> Option<Origin> {
    let segments = map.segments(line);
    let at = segments.binary_search_by_key(&column, |s| s[0]).ok()?;
    Some(segments[at].into())
}

/// The origin to show for a place: that of the token there, or of the first one after it in the line.
pub(super) fn shown(map: &Map, (line, column): Generated) -> Option<Origin> {
    map.before(line, column)
        .or_else(|| map.segments(line).first().map(|s| (*s).into()))
}

/// What a place in the code is part of.
#[derive(Clone, Copy, Default)]
struct Within {
    /// Tells functions apart.
    function: u32,
    /// Where the statement around it stops. None in the head of a function: that stands for the body.
    statement: Option<Generated>,
}

/// An open bracket, or the script itself.
#[derive(Clone, Copy)]
struct Level {
    open: u8,
    within: Within,
    /// The body of a function: nothing around it contains what is in it.
    body: bool,
    /// What an arrow at this level is in, until its function ends.
    outer: Option<Within>,
    /// The first place after the last comma or semicolon.
    begin: usize,
    /// The parenthesis of an `if` and the like, and whether the last one closed here was.
    control: bool,
    closed_control: bool,
}

impl Level {
    fn new(open: u8, function: u32, begin: usize) -> Self {
        Self {
            open,
            within: Within {
                function,
                statement: None,
            },
            body: false,
            outer: None,
            begin,
            control: false,
            closed_control: false,
        }
    }

    fn next(&mut self, begin: usize) {
        self.begin = begin;
        if let Some(outer) = self.outer.take() {
            self.within = outer;
        }
    }
}

impl Code {
    pub fn new(text: &str, stops: Vec<Generated>) -> Self {
        let text: Vec<u16> = text.encode_utf16().collect();
        let newline = u16::from(b'\n');
        let ends = text.iter().enumerate().filter(|(_, c)| **c == newline);
        let starts = std::iter::once(0).chain(ends.map(|(i, _)| i + 1)).collect();
        Self {
            text,
            starts,
            stops,
        }
    }

    /// Whether a statement begins there.
    pub fn stops_at(&self, at: Generated) -> bool {
        self.stops.binary_search(&at).is_ok()
    }

    fn offset(&self, (line, column): Generated) -> usize {
        let start = self.starts.get(line as usize).copied();
        start.map_or(self.text.len(), |start| start + column as usize)
    }

    /// Reads the brackets of the code once. The stops are among the places it answers for.
    fn within(&self, places: impl Iterator<Item = Generated>) -> BTreeMap<Generated, Within> {
        const CONTROL: [&str; 7] = ["if", "for", "await", "while", "switch", "catch", "with"];
        let places: BTreeSet<Generated> = places.chain(self.stops.iter().copied()).collect();
        let mut waiting = places.iter().copied().peekable();
        let mut found: Vec<Within> = Vec::with_capacity(places.len());
        let mut levels = vec![Level::new(b'{', 0, 0)];
        let mut functions = 0;
        let mut last = 0;
        let mut word = 0..0;
        for (i, c) in outside_strings(&self.text).chain([(usize::MAX, b';')]) {
            while let Some(at) = waiting.next_if(|&at| self.offset(at) <= i) {
                let top = levels.last_mut().expect("the script itself never closes");
                if self.stops_at(at) {
                    top.within.statement = Some(at);
                }
                let function = top.within.function;
                let mut statement = None;
                for level in levels.iter().rev() {
                    statement = level.within.statement;
                    if statement.is_some() || level.body || level.outer.is_some() {
                        break;
                    }
                }
                found.push(Within {
                    function,
                    statement,
                });
            }
            if c.is_ascii_whitespace() {
                continue;
            }
            let begin = found.len();
            let top = levels.last_mut().expect("the script itself never closes");
            match c {
                b'>' if last == b'=' => {
                    found[top.begin..]
                        .iter_mut()
                        .for_each(|w| w.statement = None);
                    functions += 1;
                    top.outer.get_or_insert(top.within);
                    top.within = Within {
                        function: functions,
                        statement: None,
                    };
                }
                b'(' | b'[' | b'{' => {
                    let method = c == b'{' && last == b')' && !top.closed_control;
                    let arrow = c == b'{' && last == b'>' && top.outer.is_some();
                    if method {
                        found[top.begin..]
                            .iter_mut()
                            .for_each(|w| w.statement = None);
                        functions += 1;
                    }
                    let function = if method {
                        functions
                    } else {
                        top.within.function
                    };
                    let mut level = Level::new(c, function, begin);
                    level.body = method || arrow;
                    if c == b'(' && is_word(last) {
                        let word = String::from_utf16_lossy(&self.text[word.clone()]);
                        level.control = CONTROL.contains(&word.as_str());
                    }
                    levels.push(level);
                }
                b')' | b']' | b'}' => {
                    // A bracket in a regular expression has no partner.
                    let open = match c {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    let from = |open| levels.iter().rposition(|level| level.open == open);
                    if let Some(at) = from(open).filter(|&at| at > 0 && Some(at) >= from(b'{')) {
                        let control = levels[at].control;
                        levels.truncate(at);
                        let top = levels.last_mut().expect("the script itself never closes");
                        top.closed_control = control;
                        if c == b'}' && is_over(&self.text[i + 1..]) {
                            top.next(begin);
                            top.within.statement = None;
                        }
                    }
                }
                b',' => top.next(begin),
                b';' => {
                    top.next(begin);
                    top.within.statement = None;
                }
                _ if is_word(c) => {
                    if word.end != i {
                        word.start = i;
                    }
                    word.end = i + 1;
                }
                _ => {}
            }
            last = c;
        }
        places.into_iter().zip(found).collect()
    }

    /// Where to stop for a line of `source`, or for the next one that can: at the first statement of
    /// each function that has one there, since a template line can be several. A line without a
    /// statement of its own can be part of one, and in a template of one the compiler made.
    pub fn find(
        &self,
        map: &Map,
        source: u32,
        line: u32,
        column: Option<u32>,
    ) -> Option<Vec<Generated>> {
        let mut written: Vec<(Origin, Generated)> = self
            .stops
            .iter()
            .filter_map(|&stop| Some((written(map, stop)?, stop)))
            .filter(|(at, _)| at.source == source && at.line >= line)
            .collect();
        let tokens: Vec<(u32, Generated)> = (0..)
            .zip(&map.lines)
            .flat_map(|(at, segments)| segments.iter().map(move |s| (*s, (at, s[0]))))
            .filter(|([_, from, of, _], _)| *from == source && *of >= line)
            .map(|([_, _, of, _], at)| (of, at))
            .collect();
        let lines: BTreeSet<u32> = written
            .iter()
            .map(|(at, _)| at.line)
            .chain(tokens.iter().map(|(of, _)| *of))
            .collect();
        let within = self.within(tokens.iter().map(|(_, at)| *at));
        for of in lines {
            if written.iter().any(|(at, _)| at.line == of) {
                written.retain(|(at, _)| at.line == of);
                return Some(match column.filter(|_| of == line) {
                    Some(column) => at_column(&written, column),
                    None => first_of_each(&within, &written),
                });
            }
            let around: BTreeSet<Generated> = tokens
                .iter()
                .filter(|(token, _)| *token == of)
                .filter_map(|(_, at)| within[at].statement)
                .collect();
            if !around.is_empty() {
                let begins = |at: &&Generated| {
                    shown(map, **at).is_some_and(|at| at.source == source && at.line == of)
                };
                let own: Vec<Generated> = around.iter().filter(begins).copied().collect();
                return Some(if own.is_empty() {
                    around.into_iter().collect()
                } else {
                    one_per_function(&within, own)
                });
            }
        }
        None
    }
}

/// Also every copy of these: the compiler may have written a statement out more than once.
fn first_of_each(
    within: &BTreeMap<Generated, Within>,
    all: &[(Origin, Generated)],
) -> Vec<Generated> {
    let first = one_per_function(within, all.iter().map(|(_, at)| *at).collect());
    let kept = all.iter().filter(|(_, at)| first.contains(at));
    let kept: BTreeSet<Origin> = kept.map(|(origin, _)| *origin).collect();
    let copies = all.iter().filter(|(origin, _)| kept.contains(origin));
    copies.map(|(_, at)| *at).collect()
}

fn one_per_function(
    within: &BTreeMap<Generated, Within>,
    mut all: Vec<Generated>,
) -> Vec<Generated> {
    let mut seen = BTreeSet::new();
    all.retain(|at| seen.insert(within[at].function));
    all
}

fn at_column(all: &[(Origin, Generated)], column: u32) -> Vec<Generated> {
    let columns = all.iter().map(|(at, _)| at.column);
    let next = columns.clone().filter(|c| *c >= column).min();
    let wanted = next.or_else(|| columns.max());
    all.iter()
        .filter(|(at, _)| Some(at.column) == wanted)
        .map(|(_, at)| *at)
        .collect()
}

/// The characters of `code` that are not in a string.
fn outside_strings(code: &[u16]) -> impl Iterator<Item = (usize, u8)> + '_ {
    let mut quote = None;
    let mut escaped = false;
    code.iter().enumerate().filter_map(move |(i, &c)| {
        let c = u8::try_from(c).unwrap_or(b'_');
        if let Some(open) = quote {
            if !std::mem::take(&mut escaped) {
                escaped = c == b'\\';
                // A quote in a regular expression has no partner.
                if c == open || (c == b'\n' && open != b'`') {
                    quote = None;
                }
            }
            return None;
        }
        if matches!(c, b'"' | b'\'' | b'`') {
            quote = Some(c);
        }
        Some((i, c))
    })
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')
}

/// Whether a statement that ended in a brace is over, by what comes after it.
fn is_over(rest: &[u16]) -> bool {
    let mut rest = rest.iter().map(|&c| u8::try_from(c).unwrap_or(b'_'));
    let next = rest.find(|c| !c.is_ascii_whitespace());
    next.is_none_or(|c| c == b'}' || is_word(c))
}

/// Where line `at` of `old` is in `new`: moved with the text around it, else the nearest line that
/// says the same, else the same one if it was only rewritten. None if it is gone.
pub(super) fn follow(old: &str, new: &str, at: u32) -> Option<u32> {
    if old == new {
        return Some(at);
    }
    let lines = |text| -> Vec<&str> { str::lines(text).map(str::trim).collect() };
    let (old, new) = (lines(old), lines(new));
    let line = at as usize;
    let same = |(a, b): &(&&str, &&str)| a == b;
    let head = old.iter().zip(&new).take_while(same).count();
    if line < head {
        return Some(at);
    }
    let short = old.len().min(new.len()) - head;
    let ends = old.iter().rev().zip(new.iter().rev());
    let tail = ends.take(short).take_while(same).count();
    if line >= old.len() - tail {
        return Some((line + new.len() - old.len()) as u32);
    }
    let text = old[line];
    let changed = head..new.len() - tail;
    changed
        .filter(|&i| !text.is_empty() && new[i] == text)
        .min_by_key(|i| i.abs_diff(line))
        .or_else(|| (old.len() == new.len()).then_some(line))
        .map(|i| i as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map from `(generated line, column) -> (line, column)`.
    fn map(places: &[(Generated, Generated)]) -> Map {
        let mut map = Map::parse(r#"{"sources":["a.vue"],"mappings":""}"#).unwrap();
        for &((line, column), (to, at)) in places {
            let line = line as usize;
            map.lines.resize(map.lines.len().max(line + 1), Vec::new());
            map.lines[line].push([column, 0, to, at]);
        }
        map
    }

    fn stop_at(code: &str, line: u32, text: &str) -> Generated {
        let of = code.lines().nth(line as usize).unwrap();
        (line, of.find(text).unwrap() as u32)
    }

    #[test]
    fn a_line_stops_once_in_each_function_it_became() {
        let code = "go(() => one(), () => two());\ndone(); late();\n";
        let at = |line, text| stop_at(code, line, text);
        let stops = [
            at(0, "go"),
            at(0, "one"),
            at(0, "two"),
            at(1, "done"),
            at(1, "late"),
        ];
        let map = map(&[
            (stops[0], (4, 0)),
            (stops[1], (4, 9)),
            (stops[2], (4, 22)),
            (stops[3], (7, 0)),
            (stops[4], (7, 8)),
        ]);
        let code = Code::new(code, stops.to_vec());
        assert_eq!(code.find(&map, 0, 4, None), Some(stops[..3].to_vec()));
        assert_eq!(code.find(&map, 0, 4, Some(10)), Some(vec![stops[2]]));
        // The next line that can stop, and only its first statement.
        assert_eq!(code.find(&map, 0, 5, None), Some(vec![stops[3]]));
        assert_eq!(code.find(&map, 0, 7, Some(3)), Some(vec![stops[4]]));
        assert_eq!(code.find(&map, 0, 8, None), None);
    }

    /// By what they are marked with: `!` where the engine can stop, and `?` for the places to tell of.
    fn statements(marked: &str) -> Vec<(u32, Option<u32>)> {
        let (mut text, mut stops, mut places) = (String::new(), Vec::new(), Vec::new());
        for c in marked.chars() {
            let at = (0, text.len() as u32);
            match c {
                '!' => stops.push(at),
                '?' => places.push(at),
                _ => text.push(c),
            }
        }
        let code = Code::new(&text, stops.clone());
        let within = code.within(places.iter().copied());
        let number = |stop| stops.iter().position(|&s| s == stop).unwrap() as u32;
        places
            .iter()
            .map(|at| within[at])
            .map(|at| (at.function, at.statement.map(number)))
            .collect()
    }

    #[test]
    fn a_place_belongs_to_the_statement_and_the_function_around_it() {
        let inside = |marked: &str| statements(marked);
        // After a function in the same statement, and after the one before it.
        assert_eq!(
            inside("!on(() => !a(), (e) => { !b(); }, ?c); !f(); ?g"),
            [(0, Some(0)), (0, None)]
        );
        assert_eq!(
            inside("!return x, !list([1, ?t], (i) => ?{"),
            [(0, Some(1)), (1, None)]
        );
        // The head of a function stands for its body.
        assert_eq!(
            inside("!x = { ?go(?n, m = 1) { !y(?n); } }"),
            [(0, None), (0, None), (1, Some(1))]
        );
        assert_eq!(inside("!x(async (?n) => n);"), [(0, None)]);
        assert_eq!(inside("!class A {} ?function f(a) {}"), [(0, None)]);
        // These are none.
        assert_eq!(
            inside("if (!a > b) { ?c } !d({ ?e: 1 })"),
            [(0, None), (0, Some(1))]
        );
        assert_eq!(inside("!log('=> {', ?a)"), [(0, Some(0))]);
        // A bracket without a partner does not outlive its block.
        assert_eq!(inside("(a) => { !b(/\\(/) } !c(?d)"), [(0, Some(1))]);
        assert_eq!(inside("!b(/\"/);\n!c(?d)"), [(0, Some(1))]);
    }

    #[test]
    fn a_template_line_is_not_what_only_mentions_its_element() {
        let code = "var a = first();\nvar t = text(a);\nvar b = next(a);\non(a, function go() {\n  return up();\n});\n";
        let at = |line, text| stop_at(code, line, text);
        let stops = [
            at(0, "var"),
            at(1, "var"),
            at(2, "var"),
            at(3, "on"),
            at(4, "return"),
        ];
        let map = map(&[
            (at(0, "a ="), (0, 0)),
            (at(1, "a)"), (0, 0)),
            (at(2, "b"), (1, 0)),
            (at(2, "a)"), (0, 0)),
            (at(3, "a,"), (0, 0)),
            (at(4, "up"), (0, 9)),
        ]);
        let code = Code::new(code, stops.to_vec());
        assert_eq!(code.find(&map, 0, 0, None), Some(vec![stops[0], stops[4]]));
        assert_eq!(code.find(&map, 0, 1, None), Some(vec![stops[2]]));
    }

    #[test]
    fn a_template_line_stops_in_the_statement_the_compiler_made_of_it() {
        let code = "expose();\nconst a = 1;\nreturn open(), create(\"p;\", [\n  text(a)\n]);\n";
        let (glue, own, render) = ((0, 0), (1, 0), (2, 0));
        let token = stop_at(code, 3, "text");
        // The declaration of a function is no part of the statement before it.
        let map = map(&[(own, (1, 0)), ((1, 6), (0, 6)), (token, (9, 4))]);
        let code = Code::new(code, vec![glue, own, render]);
        assert_eq!(code.find(&map, 0, 0, None), Some(vec![own]));
        assert_eq!(code.find(&map, 0, 5, None), Some(vec![render]));
        assert_eq!(written(&map, render), None);
        assert_eq!(shown(&map, own).map(|at| at.line), Some(1));
    }

    #[test]
    fn a_line_is_followed_through_an_edit() {
        let old = "a\nb\n}\nc\n}\n";
        assert_eq!(follow(old, "x\ny\na\nb\n}\nc\n}\n", 3), Some(5));
        assert_eq!(follow(old, "a\nb\n}\nnew\nc\n}\n", 4), Some(5));
        assert_eq!(follow(old, "a\nb\n}\nc2\n}\n", 3), Some(3));
        assert_eq!(follow(old, "a\nb\n}\n}\n", 3), None);
        assert_eq!(follow("a\r\nb\r\n", "new\na\nb\n", 1), Some(2));
        // Moved past another edit.
        assert_eq!(follow("a\nb\nc\nd\n", "a2\nc\nb\nd2\n", 2), Some(1));
    }
}
