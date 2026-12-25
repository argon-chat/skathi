//! Lines of a source file in the code made from it: where the engine can stop for one, and where it
//! went when the file was edited. Everything counts from 0.

use super::maps::{Map, Origin};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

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

    fn place(&self, offset: usize) -> Generated {
        let line = self.starts.partition_point(|start| *start <= offset) - 1;
        (line as u32, (offset - self.starts[line]) as u32)
    }

    /// The name that begins there.
    pub fn word(&self, at: Generated) -> Option<String> {
        let rest = self.text.get(self.offset(at)..)?;
        let end = rest.iter().position(|c| !in_word(*c));
        let word = &rest[..end.unwrap_or(rest.len())];
        (!word.is_empty()).then(|| String::from_utf16_lossy(word))
    }

    /// The parts of the code outside of every bracket, in order.
    pub fn outermost(&self) -> Vec<Range<Generated>> {
        let (mut parts, mut depth, mut from) = (Vec::new(), 0u32, 0);
        for (i, c) in outside_strings(&self.text) {
            match c {
                b'(' | b'[' | b'{' => {
                    if depth == 0 {
                        parts.push(self.place(from)..self.place(i));
                    }
                    depth += 1;
                }
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    from = i;
                }
                _ => {}
            }
        }
        if depth == 0 {
            parts.push(self.place(from)..(u32::MAX, 0));
        }
        parts
    }

    /// Where the function ends whose head or body begins at `from`.
    pub fn end_of_function(&self, from: Generated) -> Generated {
        let from = self.offset(from).min(self.text.len());
        let (mut depth, mut body, mut arrow) = (0u32, false, false);
        let mut last = b'>';
        for (i, c) in outside_strings(&self.text[from..]) {
            if c.is_ascii_whitespace() {
                continue;
            }
            let before = std::mem::replace(&mut last, c);
            let end = match c {
                b'(' | b'[' | b'{' => {
                    body |= c == b'{' && depth == 0 && matches!(before, b')' | b'>');
                    depth += 1;
                    false
                }
                b')' | b']' | b'}' => {
                    depth = match depth.checked_sub(1) {
                        Some(depth) => depth,
                        None => return self.place(from + i),
                    };
                    depth == 0 && body
                }
                b',' | b';' => depth == 0 && arrow,
                b'>' => {
                    arrow |= depth == 0 && before == b'=';
                    false
                }
                _ => false,
            };
            if end {
                return self.place(from + i);
            }
        }
        (u32::MAX, 0)
    }

    /// Reads the brackets of the code once, up to the last of `places`.
    fn within(&self, places: impl Iterator<Item = Generated>) -> BTreeMap<Generated, Within> {
        const CONTROL: [&str; 7] = ["if", "for", "await", "while", "switch", "catch", "with"];
        let mut places: BTreeSet<Generated> = places.collect();
        let end = places.last().copied().unwrap_or_default();
        places.extend(self.stops.iter().take_while(|stop| **stop <= end));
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
            // What comes next tells whether the last ones are in the head of a function.
            if waiting.peek().is_none() && matches!(c, b';' | b'{') {
                break;
            }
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
        let last = written.iter().map(|(at, _)| at.line).min();
        written.retain(|(at, _)| Some(at.line) == last);
        let tokens: Vec<(u32, Generated)> = (0..)
            .zip(&map.lines)
            .flat_map(|(at, segments)| segments.iter().map(move |s| (*s, (at, s[0]))))
            .filter(|([_, from, of, _], _)| *from == source && *of >= line)
            .filter(|([_, _, of, _], _)| last.is_none_or(|last| *of <= last))
            .map(|([_, _, of, _], at)| (of, at))
            .collect();
        let lines: BTreeSet<u32> = written
            .iter()
            .map(|(at, _)| at.line)
            .chain(tokens.iter().map(|(of, _)| *of))
            .collect();
        let asked = tokens.iter().map(|(_, at)| *at);
        let within = self.within(asked.chain(written.iter().map(|(_, at)| *at)));
        for of in lines {
            if last == Some(of) {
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

fn in_word(c: u16) -> bool {
    u8::try_from(c).map_or(true, |c| {
        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')
    })
}

/// A name in an expression.
pub(super) struct Word {
    /// In UTF-16.
    pub at: Range<usize>,
    pub text: String,
    /// It names a property and no variable: `a.name` or `{ name: 1 }`.
    pub property: bool,
    /// `{ name }`, which names both.
    pub shorthand: bool,
}

pub(super) fn words(code: &str) -> impl Iterator<Item = Word> {
    let text: Vec<u16> = code.encode_utf16().collect();
    let seen: Vec<(usize, u8)> = outside_strings(&text).collect();
    let mut brackets = Vec::new();
    let mut words = Vec::new();
    let mut before = [b' '; 2];
    let mut n = 0;
    while let Some(&(from, c)) = seen.get(n) {
        if !in_word(c.into()) {
            match c {
                b'(' | b'[' | b'{' => brackets.push(c),
                b')' | b']' | b'}' => drop(brackets.pop()),
                _ => {}
            }
            if !c.is_ascii_whitespace() {
                before = [before[1], c];
            }
            n += 1;
            continue;
        }
        let mut end = from;
        while seen
            .get(n)
            .is_some_and(|&(i, c)| i == end && in_word(c.into()))
        {
            (end, n) = (end + 1, n + 1);
        }
        let next = seen[n..].iter().find(|(_, c)| !c.is_ascii_whitespace());
        let next = next.map_or(b'}', |(_, c)| *c);
        let member = before[1] == b'.' && before[0] != b'.';
        let first = brackets.last() == Some(&b'{') && matches!(before[1], b'{' | b',');
        words.push(Word {
            at: from..end,
            text: String::from_utf16_lossy(&text[from..end]),
            property: member || (first && next == b':'),
            shorthand: first && matches!(next, b',' | b'}'),
        });
        before = [before[1], b'_'];
    }
    words.into_iter()
}

/// The characters of `code` outside of strings, regular expressions and comments. What a template
/// string inserts comes in parentheses.
fn outside_strings(code: &[u16]) -> impl Iterator<Item = (usize, u8)> + '_ {
    #[derive(Clone, Copy)]
    enum Inside {
        Code,
        Quote(u8),
        Regex { class: bool },
        Block { from: usize },
        Line,
    }
    let at = |i: usize| {
        let c = code.get(i).copied().unwrap_or_default();
        u8::try_from(c).unwrap_or(b'_')
    };
    let mut inside = Inside::Code;
    let mut escaped = false;
    let mut dollar = false;
    // The braces open in each `${`.
    let mut inserted: Vec<u32> = Vec::new();
    // Of the last word, the end too.
    let (mut word, mut last) = (0, 0);
    (0..code.len()).filter_map(move |i| {
        let c = at(i);
        if std::mem::take(&mut escaped) {
            return None;
        }
        let dollar = std::mem::replace(&mut dollar, c == b'$');
        match inside {
            Inside::Code => {}
            Inside::Quote(b'`') if dollar && c == b'{' => {
                inserted.push(0);
                inside = Inside::Code;
                last = i;
                return Some((i, b'('));
            }
            Inside::Quote(open) => {
                escaped = c == b'\\';
                if c == open || (c == b'\n' && open != b'`') {
                    inside = Inside::Code;
                }
                return None;
            }
            Inside::Regex { class } => {
                escaped = c == b'\\';
                match c {
                    b'[' => inside = Inside::Regex { class: true },
                    b']' => inside = Inside::Regex { class: false },
                    b'/' if !class => inside = Inside::Code,
                    b'\n' => inside = Inside::Code,
                    _ => {}
                }
                last = i;
                return None;
            }
            Inside::Block { from } => {
                if c == b'/' && at(i - 1) == b'*' && i > from + 2 {
                    inside = Inside::Code;
                }
                return None;
            }
            Inside::Line => {
                if c == b'\n' {
                    inside = Inside::Code;
                }
                return None;
            }
        }
        if c.is_ascii_whitespace() {
            return Some((i, c));
        }
        let mut told = c;
        match c {
            b'"' | b'\'' | b'`' => inside = Inside::Quote(c),
            b'/' if at(i + 1) == b'*' => {
                inside = Inside::Block { from: i };
                return None;
            }
            b'/' if at(i + 1) == b'/' => {
                inside = Inside::Line;
                return None;
            }
            b'/' if !ends_value(&code[word..code.len().min(last + 1)]) => {
                inside = Inside::Regex { class: false };
                return None;
            }
            b'{' => {
                if let Some(open) = inserted.last_mut() {
                    *open += 1;
                }
            }
            b'}' => match inserted.last_mut() {
                Some(0) => {
                    inserted.pop();
                    inside = Inside::Quote(b'`');
                    told = b')';
                }
                Some(open) => *open -= 1,
                None => {}
            },
            _ => {}
        }
        if !is_word(c) || last + 1 != i || !is_word(at(last)) {
            word = i;
        }
        last = i;
        Some((i, told))
    })
}

/// Whether a slash after this divides, and begins no regular expression.
fn ends_value(code: &[u16]) -> bool {
    const BEFORE: [&str; 13] = [
        "return", "typeof", "case", "in", "of", "delete", "void", "throw", "new", "else", "do",
        "await", "yield",
    ];
    let text = String::from_utf16_lossy(code);
    match text.bytes().last() {
        Some(b')' | b']' | b'}' | b'"' | b'\'' | b'`' | b'/') => true,
        Some(c) => (is_word(c) || !c.is_ascii()) && !BEFORE.contains(&text.as_str()),
        None => false,
    }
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

/// Where line `at` of `old` is in `new`. None if it is gone, or if several lines could be it.
pub(super) fn follow(old: &str, new: &str, at: u32) -> Option<u32> {
    if old == new {
        return Some(at);
    }
    let lines = |text| -> Vec<&str> { str::lines(text).map(str::trim).collect() };
    let (old, new) = (lines(old), lines(new));
    let line = at as usize;
    let text = *old.get(line)?;
    let kept = kept(&old, &new);
    let once = |lines: &[&str], text: &str| lines.iter().filter(|line| **line == text).count() == 1;

    // How much of what is above line `line` of `old` is above line `i` of `new` too.
    let run = |line: usize, i: usize| {
        let above = old[..line].iter().rev().zip(new[..i].iter().rev());
        let above = above.take_while(|(a, b)| a == b);
        let above = above.filter(|(a, _)| a.contains(char::is_alphanumeric));
        above.take(50).count()
    };
    // A line that no other surely became, and that has the most of it.
    let pairs = kept
        .iter()
        .enumerate()
        .filter(|(from, _)| old[*from] == text);
    let sure = pairs.filter_map(|(from, to)| to.filter(|&to| run(from, to) > 0));
    let taken: BTreeSet<usize> = sure.collect();
    let free = (0..new.len()).filter(|i| new[*i] == text && !taken.contains(i));
    let mut free: Vec<(usize, usize)> = free.map(|i| (run(line, i), i)).collect();
    free.sort_unstable_by(|a, b| b.cmp(a));
    let moved = match free[..] {
        [(run, i)] if run > 0 && !text.is_empty() => Some(i),
        [(run, i), (next, _), ..] if run > next && !text.is_empty() => Some(i),
        _ => None,
    };

    // Between the nearest lines around it that surely stayed.
    let tells = |i: usize| {
        let words = old[i].contains(char::is_alphanumeric);
        kept[i].is_some_and(|to| {
            words && (run(i, to) > 0 || (once(&old, old[i]) && once(&new, old[i])))
        })
    };
    let above = (0..line).rev().find(|&i| tells(i));
    let below = (line + 1..old.len()).find(|&i| tells(i));
    let of = |i: Option<usize>| i.and_then(|i| kept[i]);
    let before = above.map_or(0, |i| i + 1)..below.unwrap_or(old.len());
    let now = of(above).map_or(0, |i| i + 1)..of(below).unwrap_or(new.len());
    if let Some(to) = kept[line]
        && (moved.is_none() || run(line, to) > 0)
        && (above.or(below).is_some() || (once(&old, text) && once(&new, text)))
        && once(&old[before], text)
        && once(&new[now], text)
    {
        return Some(to as u32);
    }
    if let Some(to) = moved {
        return Some(to as u32);
    }
    // The first line of what moved, such as the head of a function.
    if once(&old, text) && once(&new, text) {
        let to = new.iter().position(|other| *other == text)?;
        let next = |lines: &[&str]| {
            lines
                .iter()
                .find(|line| !line.is_empty())
                .map(|l| l.to_string())
        };
        let below = next(&old[line + 1..]);
        let words = below.as_ref()?.contains(char::is_alphanumeric);
        return (words && below == next(&new[to + 1..])).then_some(to as u32);
    }
    // Rewritten where it was, with as many lines as before.
    let (first, last) = (
        (0..line).rev().find(|&i| kept[i].is_some()),
        (line + 1..old.len()).find(|&i| kept[i].is_some()),
    );
    let start = first.map_or(0, |i| i + 1);
    let new_start = of(first).map_or(0, |i| i + 1);
    let size = last.unwrap_or(old.len()) - start;
    let same_size = of(last).unwrap_or(new.len()).checked_sub(new_start) == Some(size);
    (same_size && size <= 3 && !new.contains(&text)).then(|| (new_start + line - start) as u32)
}

/// Where each line of `old` went, by the shortest edit (Myers). Past [`LONGEST_EDIT`] only what the
/// two begin and end with is looked at.
fn kept(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    const LONGEST_EDIT: usize = 1500;
    let mut kept = vec![None; old.len()];
    let same = |(a, b): &(&&str, &&str)| a == b;
    let head = old.iter().zip(new).take_while(same).count();
    let short = old.len().min(new.len()) - head;
    let ends = old.iter().rev().zip(new.iter().rev());
    let tail = ends.take(short).take_while(same).count();
    for i in 0..head {
        kept[i] = Some(i);
    }
    for i in 1..=tail {
        kept[old.len() - i] = Some(new.len() - i);
    }
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let (n, m) = (a.len() as isize, b.len() as isize);
    // The furthest line of `a` on each diagonal, for each length of the edit.
    let mut steps: Vec<Vec<isize>> = Vec::new();
    let get = |step: &[isize], k: isize| step[(k + step.len() as isize / 2) as usize];
    let down = |step: &[isize], d: isize, k: isize| {
        k == -d || (k != d && get(step, k - 1) < get(step, k + 1))
    };
    let length = (0..=(a.len() + b.len()).min(LONGEST_EDIT) as isize).find(|&d| {
        let mut step = vec![-1; 2 * d as usize + 3];
        for k in (-d..=d).step_by(2) {
            let mut x = match steps.last() {
                None => 0,
                Some(last) if down(last, d, k) => get(last, k + 1),
                Some(last) => get(last, k - 1) + 1,
            };
            while x < n && x - k < m && a[x as usize] == b[(x - k) as usize] {
                x += 1;
            }
            step[(k + d + 1) as usize] = x;
            if x >= n && x - k >= m {
                steps.push(step);
                return true;
            }
        }
        steps.push(step);
        false
    });
    let Some(length) = length else { return kept };
    let (mut x, mut y) = (n, m);
    for d in (0..=length).rev() {
        let k = x - y;
        let (from_x, from_y) = if d == 0 {
            (0, 0)
        } else {
            let last = &steps[d as usize - 1];
            let k = if down(last, d, k) { k + 1 } else { k - 1 };
            (get(last, k), get(last, k) - k)
        };
        while x > from_x && y > from_y {
            (x, y) = (x - 1, y - 1);
            kept[head + x as usize] = Some(head + y as usize);
        }
        (x, y) = (from_x, from_y);
    }
    kept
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
    fn what_is_outside_of_every_bracket_is_found() {
        let text = "var a=1,b=f(a)+`${a}`;function c(a){return[a]}c";
        let parts = Code::new(text, vec![]).outermost();
        let parts = parts.iter().map(|part| {
            let end = (part.end.1 as usize).min(text.len());
            let end = if part.end.0 > 0 { text.len() } else { end };
            &text[part.start.1 as usize..end]
        });
        let parts: Vec<&str> = parts.collect();
        assert_eq!(parts, ["var a=1,b=f", ")+`$", "}`;function c", ")", "}c"]);
    }

    #[test]
    fn a_function_ends_with_its_body_or_its_expression() {
        let end = |text: &str, from: &str| {
            let (_, column) =
                Code::new(text, vec![]).end_of_function((0, text.find(from).unwrap() as u32));
            text[text.find(from).unwrap()..column as usize].to_owned()
        };
        assert_eq!(
            end("function f(a={}){if(a){b}}g()", "f("),
            "f(a={}){if(a){b}"
        );
        assert_eq!(
            end("x({f(a){return`}${a}`}},1)", "{return"),
            "{return`}${a}`"
        );
        assert_eq!(end("k(a=>({a}),1)", "a=>"), "a=>({a})");
        assert_eq!(end("k((a,b)=>a?{b}:b)", "(a,b)"), "(a,b)=>a?{b}:b");
        assert_eq!(end("k((a)=>{let b=/}/;b});c", "(a)=>"), "(a)=>{let b=/}/;b");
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
        // A regular expression, a comment, and code in a template string.
        let handlers = |text| inside(&format!("!list({text}, () => ?a, () => ?b)"));
        for text in [
            "/[`/]/g",
            "a / b",
            "x.replace(/`/, y / 2)",
            "/* ` */ 1",
            "`${a(`{`)}`",
        ] {
            assert_eq!(handlers(text), [(1, None), (2, None)], "{text}");
        }
        assert_eq!(
            inside("!f(`${list(() => { !b(?c); })} (`, ?d)"),
            [(1, Some(1)), (0, Some(0))]
        );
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
    }

    #[test]
    fn a_line_does_not_move_to_another_function() {
        let one = "function one() {\n  count += 1;\n}\n\n";
        let two = "function two() {\n  log();\n  count += 1;\n}\n\n";
        let (old, line) = (format!("{one}{two}end();\n"), 6);
        assert_eq!(
            follow(&old, &format!("a\nb\n{one}{two}start();\n"), line),
            Some(8)
        );
        assert_eq!(follow(&old, &format!("{two}{one}end();\n"), line), Some(2));
        assert_eq!(follow(&old, &format!("a\n{one}finish();\n"), line), None);
        let head = 4;
        assert_eq!(follow(&old, &format!("{two}{one}end();\n"), head), Some(0));
        let rewritten = two.replace("log();", "log(1);\n  log(2);");
        assert_eq!(
            follow(&old, &format!("{one}{rewritten}finish();\n"), line),
            Some(7)
        );
        // Two alike, and nothing to tell which.
        let three = "function three() {\n  count += 1;\n  count += 1;\n}\n";
        assert_eq!(
            follow(&format!("{one}{two}"), &format!("a\n{three}"), line),
            None
        );
    }

    #[test]
    fn a_large_edit_is_compared_quickly() {
        let old: String = (0..20_000).map(|i| format!("old{i}();\n")).collect();
        let new: String = (0..20_000).map(|i| format!("new{i}();\n")).collect();
        let started = std::time::Instant::now();
        assert_eq!(follow(&old, &new, 10_000), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
