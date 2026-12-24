//! Turn whatever stopped a recipe into one fault an agent can act on.
use super::{
    source::{Site, Source, Style},
    words,
};
use crate::kernel::fault::Fault;
use psychoscript::{Diagnostic, DiagnosticKind};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Mutex};

pub const NO_CLOCK: &str = "Recipes have no clock";
pub const NO_RANDOM: &str = "Recipes have no unseeded randomness";
/// Starts a message that the prelude wrote as JSON.
const MARK: char = '\u{1}';

/// What the running recipe has told us so far.
#[derive(Default)]
pub struct State {
    /// The line of the latest modelling call, for limits that have no line.
    pub last: Option<u32>,
    pub functions: Vec<String>,
    pub methods: Vec<String>,
    /// The last built-in call that went through a long text or list, and how
    /// many there were.
    pub long: (String, u32),
    /// Whether it was one too many.
    pub stopped: bool,
}
/// How often a run went into each block, by line, and which was the latest.
#[derive(Default)]
pub struct Turns {
    pub last: Option<u32>,
    counts: BTreeMap<u32, u64>,
}
impl Turns {
    pub fn enter(&mut self, line: u32) {
        self.last = Some(line);
        *self.counts.entry(line).or_default() += 1;
    }
    /// The busiest blocks in words, the busiest first.
    fn busiest(&self) -> Option<(u32, String)> {
        let mut all: Vec<(u32, u64)> = self.counts.iter().map(|(l, n)| (*l, *n)).collect();
        all.sort_by_key(|&(line, n)| (std::cmp::Reverse(n), line));
        let rest: String = all.iter().skip(1).take(2).filter(|x| x.1 > 1).map(|(l, n)| format!(", {n} times into line {l}")).collect();
        let (line, n) = *all.first()?;
        Some((line, format!("{n} times into the block on line {line}{rest}")))
    }
}
/// Where a library's text lies in the program. `first` is the line before it.
pub struct Segment {
    pub name: String,
    pub first: u32,
    pub last: u32,
}
impl Segment {
    pub fn holds(&self, line: u32) -> bool {
        line > self.first && line <= self.last
    }
}
pub struct Trouble<'a> {
    pub source: &'a Source,
    pub state: &'a Mutex<State>,
    /// Lines of ours before the recipe's first.
    pub first: u32,
    pub segments: &'a [Segment],
    /// Counts how often a recipe goes into its blocks by running it again.
    pub repeat: &'a dyn Fn() -> Turns,
}

impl Trouble<'_> {
    /// Recipe lines only. Ours are never shown.
    fn own(&self, line: u32) -> Option<u32> {
        line.checked_sub(self.first).filter(|&l| l > 0 && l <= self.source.lines())
    }

    /// The library line that failed, in words, and the recipe's call into it.
    fn library(&self, e: &Diagnostic, text: &str) -> Option<(String, Option<u32>)> {
        let at = e.location?.0;
        let s = self.segments.iter().find(|s| s.holds(at))?;
        let call = text.lines().find_map(|l| {
            let at = l.trim().strip_prefix("at ")?.split_once("<program>:")?.1;
            self.own(at.split(':').next()?.parse().ok()?)
        });
        Some((format!(" This is at line {} of {}.", at - s.first, s.name), call))
    }

    pub fn syntax(&self, e: &Diagnostic) -> Box<Fault> {
        let text = e.message_lossy();
        let text = first_line(&text).trim_start_matches("SyntaxError: ");
        let text = text.split(" Code must be plain JavaScript").next().unwrap_or(text).trim_end_matches('.');
        if text.contains("end of input")
            && let Some((line, bracket)) = self.source.unclosed()
        {
            let close = match bracket { '(' => ')', '[' => ']', _ => '}' };
            return Fault::new("syntax", format!("The \"{bracket}\" on line {line} is never closed."))
                .fix(format!("Add the missing \"{close}\"."))
                .line(Some(line));
        }
        let line = e.location.map(|l| l.0);
        let shown = line.map_or("", |l| self.source.line(l)).trim();
        Fault::new("syntax", format!("{text}, in: {}", clip(shown)))
            .fix("Look for a missing comma, quote or bracket just before that point.")
            .line(line)
    }

    pub fn explain(&self, e: &Diagnostic) -> Box<Fault> {
        let text = e.message_lossy();
        let head = first_line(&text);
        let mut line = e.location.and_then(|l| self.own(l.0));
        if let Some(at) = head.find(MARK)
            && let Ok(v) = serde_json::from_str::<Value>(&head[at + 1..])
        {
            return self.taught(&v, &text);
        }
        let library = self.library(e, &text);
        if let Some((_, call)) = &library {
            line = *call;
        }
        // Taken now, since looking for the loop runs the recipe again.
        let (last, call, slow) = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let timed = matches!(e.kind, DiagnosticKind::TimeoutExceeded | DiagnosticKind::SliceExceeded);
            (s.last, s.long.0.clone(), s.stopped || timed && s.long.1 > 20)
        };
        let near = last.map_or(String::new(), |l| format!(" The last modelling call was on line {l}."));
        let limit = super::TIMEOUT_MS / 1000;
        match e.kind {
            _ if slow => {
                let looping = (self.repeat)().last;
                let near = looping.map_or(near, |l| format!(" It was in the block on line {l}."));
                return Fault::new("too_slow", format!("The recipe was stopped, because it takes longer than the limit of {limit} seconds. Most of that goes into calls such as .{call}() on long texts or lists.{near}"))
                    .fix("Make such a call once, before the loop, or work on shorter texts and lists.")
                    .line(looping.or(line).or(last));
            }
            DiagnosticKind::TimeoutExceeded | DiagnosticKind::SliceExceeded => {
                let looping = (self.repeat)().last;
                let near = looping.map_or(near, |l| format!(" It was in the block on line {l}."));
                return Fault::new("too_slow", format!("The recipe was stopped, because it takes longer than the limit of {limit} seconds.{near}"))
                    .fix("Do less in each loop, or repeat a finished shape with .row(), .ring() or .grid().")
                    .line(line.or(looping).or(last));
            }
            DiagnosticKind::StepExceeded => {
                let steps = super::MAX_STEPS / 1_000_000;
                let part = super::TRACE_STEPS / 1_000_000;
                let busy = (self.repeat)().busiest();
                let went = busy.as_ref().map_or(near, |(_, went)| format!(" In its first {part} million steps it went {went}. If that is more than you meant, a loop there has no end."));
                return Fault::new("too_many_steps", format!("The recipe was stopped after {steps} million steps. A turn of a loop, a comparison in a sort or a call of your own function takes 1 or 2 steps, a built-in call such as Math.sqrt() or list.push() 50, a random number 100, a vec call about 800, a shape such as box() 2000 or more.{went}"))
                    .fix("Work out once, before the loop, what stays the same, check each loop's end, or repeat a finished shape with .row(), .ring(), .grid() or scatter().")
                    .line(busy.map(|b| b.0).or(line).or(last));
            }
            DiagnosticKind::MemoryLimitExceeded | DiagnosticKind::ObjectLimitExceeded | DiagnosticKind::StringLimitExceeded
            | DiagnosticKind::ResultLimitExceeded => {
                return Fault::new("too_much_memory", format!("The recipe used too much memory.{near}"))
                    .fix("Check for a list that grows without end, or repeat shapes with .row(), .ring() or .grid().")
                    .line(line.or(last));
            }
            _ if head.contains("Invalid array length") => {
                return Fault::new("too_much_memory", "A list in the recipe grew too long.")
                    .fix("Check for a list that grows without end, or repeat shapes with .row(), .ring() or .grid().")
                    .line(line);
            }
            _ => {}
        }
        if head.contains("SyntaxError") && let Some((place, _)) = &library {
            return Fault::new("syntax", format!("{}{place}", clip(head.trim_start_matches("SyntaxError: "))))
                .fix("Look for a missing comma, quote or bracket just before that point.");
        }
        let mut fault = self.native(e, head).line(line);
        if let Some((place, _)) = library {
            fault.message += &place;
        }
        fault
    }

    /// A fault the prelude raised, with the exact call it concerns.
    fn taught(&self, v: &Value, text: &str) -> Box<Fault> {
        let site = v["site"].as_object().map(|s| Site {
            line: s["l"].as_u64().unwrap_or_default() as u32,
            column: s["c"].as_u64().unwrap_or_default() as u32,
            link: s["n"].as_i64().unwrap_or(-1),
            name: s["name"].as_str().unwrap_or_default().into(),
        });
        let word = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        let mut line = site.as_ref().map(|s| self.source.line_of(s));
        if let Some(given) = v.get("line") {
            line = given.as_u64().map(|l| l as u32);
        }
        let mut fix = word("fix");
        if let (Some(site), Some([wrong, right])) = (&site, v["swap"].as_array().map(Vec::as_slice)) {
            let (wrong, right) = (wrong.as_str().unwrap_or_default(), right.as_str().unwrap_or_default());
            let on = |flag: &str| v[flag] == true;
            let styles: &[Style] = if on("option") { &[Style::Option] }
                else if on("quoted") { &[Style::Quoted] }
                else if on("raw") { &[Style::Raw] }
                else if on("name") { &[Style::Quoted, Style::Option] }
                else { &[Style::Word] };
            let found = styles.iter().find_map(|&s| {
                self.source.correct(site, wrong, right, s).or_else(|| self.source.correct_line(line?, wrong, right, s))
            });
            if let Some((at, mut corrected)) = found {
                // The other misspelled options on the same line.
                for pair in v["swaps"].as_array().into_iter().flatten().skip(1) {
                    let text = Source::new(&corrected);
                    let word = |i: usize| pair[i].as_str().unwrap_or_default();
                    corrected = text.correct_line(1, word(0), word(1), Style::Option).map_or(corrected, |c| c.1);
                }
                (line, fix) = (Some(at), corrected);
            } else if !on("raw") && !fix.contains(right) {
                fix = format!("Write {right} instead of {wrong}.");
            }
        }
        let message = format!("{}{}", word("message"), self.caller(text));
        let mut fault = Fault::new(&word("code"), message).fix(fix).line(line);
        fault.part = v["part"].as_str().map(Into::into);
        fault
    }

    /// Where the recipe called its own helper, when the mistake is inside one.
    fn caller(&self, text: &str) -> String {
        let frames: Vec<(&str, u32)> = text.lines().filter_map(|l| {
            let (name, at) = l.trim().strip_prefix("at ")?.split_once(" (<program>:")?;
            Some((name, self.own(at.split(':').next()?.parse().ok()?)?))
        }).collect();
        match frames.as_slice() {
            [(name, _), (_, line), ..] if *name != "<anonymous>" => format!(" This is inside {name}(), called on line {line}."),
            _ => String::new(),
        }
    }

    /// The language's own errors, reworded.
    fn native(&self, e: &Diagnostic, head: &str) -> Box<Fault> {
        let at = e.location.and_then(|l| Some(Site { line: self.own(l.0)?, column: l.1, link: -1, name: String::new() }));
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let quoted = head.split('\'').nth(1).unwrap_or_default();
        let whole = e.message_lossy();
        let context = self.caller(&whole);
        let head = head.trim_start_matches("Error: ");
        if head.contains(NO_CLOCK) {
            return Fault::new("no_clock", "Recipes have no clock, so the same recipe always builds the same model.").fix("Remove the date, or pass a value with params().");
        }
        if head.contains(NO_RANDOM) {
            return Fault::new("no_random", "Math.random() would make a different model each time.").fix("const r = random(7); r.between(0, 1)");
        }
        if head.contains("Unknown identifier") {
            if state.methods.iter().any(|m| m == quoted) {
                return Fault::new("unknown_name", format!("{quoted}() is a method of a shape, not a function.{context}")).fix(format!("shape.{quoted}(...)"));
            }
            if quoted == "Proxy" || quoted == "require" || quoted == "fetch" || quoted == "setTimeout" {
                return Fault::new("unknown_name", format!("Recipes have no {quoted}. They only have plain JavaScript and the modelling functions.{context}"));
            }
            let functions: Vec<&str> = state.functions.iter().map(String::as_str).collect();
            let mut all = self.source.declared();
            all.retain(|n| *n != quoted);
            all.extend(&functions);
            let best = words::near("function", quoted, &all);
            let fix = words::example(quoted).map(Into::into).or_else(|| {
                let best = best?;
                Some(at.as_ref().and_then(|s| self.source.correct_line(s.line, quoted, best, Style::Word)).map_or(best.into(), |c| c.1))
            });
            let list = if fix.is_none() { format!(" The functions are {}.", functions.join(", ")) } else { String::new() };
            return Fault::new("unknown_name", format!("There is no \"{quoted}\".{list}{context}")).fix(fix.unwrap_or_default());
        }
        if head.contains("before initialization") {
            if state.functions.iter().any(|f| f == quoted) {
                return Fault::new("name_hides_function", format!("This recipe has its own \"{quoted}\", which hides the function {quoted}() from the start of the block, so it cannot be used here.{context}"))
                    .fix(format!("Rename yours, such as {quoted}Part."));
            }
            return Fault::new("used_too_early", format!("\"{quoted}\" is used before the line that makes it.{context}")).fix(format!("Move `const {quoted} = ...` above this line."));
        }
        if head.contains("assign to constant") {
            return Fault::new("constant_changed", format!("\"{quoted}\" was made with const, so it cannot be given a new value.{context}"))
                .fix(format!("let {quoted} = ... where it is made, or a new const here"));
        }
        if head.contains("Cannot read properties of") {
            let what = if head.contains("of null") { "null" } else { "undefined" };
            return Fault::new("undefined_value", format!("Something here is {what}, so it has no \"{quoted}\".{context}")).fix("Check the spelling of the name before the dot, and that its function returns a value.");
        }
        if head.contains("call stack") {
            return Fault::new("endless_recursion", format!("A function keeps calling itself without an end.{context}")).fix("Stop at a depth: if (depth > 4) return shape");
        }
        if head.contains("is not a function") {
            let what = head.trim_start_matches("TypeError: ");
            return Fault::new("not_a_function", format!("{what}{context}")).fix("Check the spelling, and that the value before the dot is a shape.");
        }
        let text = head.trim_start_matches("Uncaught ");
        Fault::new("recipe_error", format!("{}{context}", clip(text)))
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}
fn clip(text: &str) -> String {
    if text.chars().count() <= 160 { text.into() } else { text.chars().take(157).chain("...".chars()).collect() }
}
