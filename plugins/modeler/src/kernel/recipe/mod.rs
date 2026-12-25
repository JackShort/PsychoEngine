//! Run a recipe program and collect its document. Owner: recipe.
//!
//! A recipe is Psychoscript with no clock, no randomness and no host access.
//! The functions it calls are themselves Psychoscript, in `prelude/`. They
//! check every argument and build the document as plain data. This side runs
//! the program, turns whatever went wrong into a [`Fault`] on the recipe's own
//! line, and checks the document once more before anyone else reads it.
mod examples;
pub mod library;
mod source;
mod trouble;
mod verify;
mod words;

#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod hostile_tests;
#[cfg(test)]
mod soft_tests;
#[cfg(test)]
mod tests;

pub use examples::{EXAMPLES, Example};

use crate::kernel::{
    check::{Finding, Level},
    doc::Doc,
    fault::{Fault, Result},
};
use psychoscript::{
    Clock, CompileOptions, HostFunction, HostValue, Limits, ProgramOptions, Runtime, Val,
    providers::{DisabledClock, DisabledRandom},
    thread_clock::ThreadClock,
};
use serde_json::{Map, Value, json};
use source::Source;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};

const PRELUDE: [&str; 7] = [
    include_str!("prelude/closed.psy"),
    include_str!("prelude/core.psy"),
    include_str!("prelude/outline.psy"),
    include_str!("prelude/shape.psy"),
    include_str!("prelude/model.psy"),
    include_str!("prelude/library.psy"),
    include_str!("prelude/finish.psy"),
];
/// The text agents read before they write a recipe.
pub const API: &str = include_str!("../../../recipes/API.md");

/// What a recipe finds without asking for it.
const NAMES: &str = "params, material, part, clip, rig, budget, finish, box, cylinder, tube, sphere, capsule, torus, \
     wedge, mesh, extrude, revolve, sweep, loft, union, hull, blend, scatter, ellipsoid, limb, rock, rect, circle, ellipse, ngon, star, slot, \
     gear, polygon, outline, arc, curve, edge, line, spline, helix, hinge, slider, spin, screw, ball, spot, mm, cm, deg, \
     polar, range, random, vec, assembly, use";
const MAX_SOURCE: usize = 128 * 1024;
/// A turn of a loop is one step and takes about 30 ns, a call of the recipe's
/// own function one or two and about 110 ns, a built-in call 50 and about
/// 40 ns. So this ends well before [`TIMEOUT_MS`] on a busy desktop.
const MAX_STEPS: u64 = 100_000_000;
/// Enough to see which blocks used up the rest.
const TRACE_STEPS: u64 = 20_000_000;
const MAX_HEAP: u64 = 256 << 20;
/// What the built-in calls of a run may go through, see `weigh` in
/// `prelude/closed.psy`: about 20 seconds of it.
const MAX_WORK: f64 = 2e10;
/// Only a safety net, in time of the processor. Steps and work are the limits
/// that give the same answer on every machine.
const TIMEOUT_MS: u64 = 20_000;
/// For the second run, which only looks for the loop.
const TRACE_MS: u64 = 4_000;

/// Lines of ours before the first of the recipe.
const FIRST: u32 = 1;

/// A finished run.
#[derive(Clone, Debug)]
pub struct Run {
    pub doc: Doc,
    /// Probable mistakes that did not stop the recipe, such as a shape that
    /// nothing uses.
    pub notes: Vec<Finding>,
    /// What the recipe printed with `console.log`.
    pub logs: Vec<String>,
    /// Library entries the recipe called, by library.
    pub used: BTreeMap<String, BTreeSet<String>>,
}

/// `params` override the values the recipe declares.
pub fn run(source: &str, params: &Map<String, Value>) -> Result<Doc> {
    program(source, params).map(|r| r.doc)
}

/// [`run`] with the notes and logs an agent should see.
pub fn program(source: &str, params: &Map<String, Value>) -> Result<Run> {
    // Reading the built-in library takes a moment, so only for those who ask.
    let shelf = if library::uses(source).is_empty() { vec![] } else { vec![library::stock().clone()] };
    library::program_with(source, params, &shelf)
}

/// Run a recipe behind a shelf of libraries. `list` returns what the libraries
/// offer instead of a document.
fn launch(source: &str, params: &Map<String, Value>, shelf: &[library::Library], list: bool) -> Result<(Value, Option<Run>)> {
    let text = Arc::new(Source::new(source));
    if source.len() > MAX_SOURCE {
        return Err(Fault::new(
            "recipe_too_long",
            format!("The recipe is {} bytes. It may be at most {MAX_SOURCE}.", source.len()),
        )
        .fix("Replace repeated code with a function or .row(), .ring() and .grid()."));
    }
    let state = Arc::new(Mutex::new(trouble::State::default()));
    // The recipe runs inside a function, so its own names may hide ours. It
    // stands first in the program, and the libraries after it: finding the
    // line of a call takes as long as the text before it, and every modelling
    // call asks for its line.
    let mut own = String::new();
    let mut segments = vec![];
    for (i, l) in shelf.iter().enumerate() {
        let names = "library, entry, own, material, params, part, clip, rig, budget, finish";
        let first = FIRST + source.split('\n').count() as u32 + 1 + own.matches('\n').count() as u32 + 1;
        own += &format!("const __shelf{i} = ({{ {NAMES} }}) => ({{ {names} }}) => (function (__kit, __host) {{\n{}\n}})()\n", l.source);
        segments.push(trouble::Segment { name: if l.id == "#new" { "the library".into() } else { l.id.clone() }, first, last: first + l.source.split('\n').count() as u32 });
    }
    let last = FIRST + source.split('\n').count() as u32 + 1 + own.matches('\n').count() as u32;
    let mut after = format!("{own}const __kit = (function (host) {{\n{}\nreturn {{ api, done, stock, facts }}\n}})(__host)\n", PRELUDE.concat());
    for (i, l) in shelf.iter().enumerate() {
        after += &format!("__kit.stock({}, {}, __shelf{i}(__kit.api))\n", Value::from(&*l.id), Value::from(&*l.version));
    }
    let wrap = |recipe: &str, end: &str| format!("const __recipe = ({{ {NAMES} }}) => (function (__kit, __host) {{\n{recipe}\n}})()\n{after}__recipe(__kit.api)\nreturn __kit.{end}()");
    let limits = Limits {
        max_steps: Some(MAX_STEPS),
        max_heap_bytes: Some(MAX_HEAP),
        timeout_ms: Some(TIMEOUT_MS),
        clock: Clock::ThreadCpu,
        max_source_bytes: Some(MAX_SOURCE * 12),
        max_result_bytes: Some(64 << 20),
        max_output_bytes: Some(32 << 10),
        ..Limits::default()
    };
    let segments = Arc::new(segments);
    let turns = Arc::new(Mutex::new(trouble::Turns::default()));
    let vm = |limits: Limits| {
        let spend = spend(&state, limits.timeout_ms);
        let (text, state, given, segments) = (text.clone(), state.clone(), Value::Object(params.clone()), segments.clone());
        let turns = turns.clone();
        let block = HostFunction::new(move |args, _| {
            if let Some(line) = args.first().and_then(HostValue::as_f64) {
                turns.lock().unwrap_or_else(|e| e.into_inner()).enter(line as u32);
            }
            HostValue::Undefined
        });
        Runtime::make()
            .clock(DisabledClock::new(trouble::NO_CLOCK))
            .random(DisabledRandom::new(trouble::NO_RANDOM))
            .program_lines(FIRST + 1, last)
            .limits(limits)
            .globals(move |_| [("__host", host(&text, &state, &given, &segments, spend.clone())), ("__block", block.clone().into())])
    };
    let options = ProgramOptions::new().typescript(true);
    let repeat = || {
        let traced = text.traced("__block");
        let limits = Limits { max_steps: Some(TRACE_STEPS), timeout_ms: Some(TRACE_MS), ..limits };
        let _ = vm(limits).execute_with(wrap(&traced, "done").as_str(), &options);
        std::mem::take(&mut *turns.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let trouble = trouble::Trouble { source: &text, state: &state, first: FIRST, segments: &segments, repeat: &repeat };
    if !list && let Err(e) = vm(limits).compile_with(source, &CompileOptions::new().typescript(true)) {
        return Err(trouble.syntax(&e).short());
    }
    let whole = if list { wrap("", "facts") } else { wrap(source, "done") };
    for l in shelf.iter().filter(|_| list) {
        // A stray bracket must not end the library early.
        if let Err(e) = vm(limits).compile_with(&l.source, &CompileOptions::new().typescript(true)) {
            let own = Source::new(&l.source);
            return Err(trouble::Trouble { source: &own, ..trouble }.syntax(&e).short());
        }
    }
    let outcome = vm(limits).execute_with(whole.as_str(), &options);
    let logs = outcome.log_lines();
    // What it printed so far helps to find out why it stopped.
    let mut value = outcome.json().map_err(|e| trouble.explain(&e).short().logs(&logs))?;
    if list {
        return Ok((value, None));
    }
    let used = serde_json::from_value(value["used"].take()).unwrap_or_default();
    let notes = value["notes"].take();
    let (doc, unused) = verify::document(value["doc"].take())?;
    let mut notes: Vec<Finding> = notes.as_array().into_iter().flatten().map(note).collect();
    notes.extend(unused);
    Ok((Value::Null, Some(Run { doc, notes, logs, used })))
}

fn note(v: &Value) -> Finding {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let line = v["line"].as_u64().map_or(String::new(), |l| format!("Line {l}: "));
    Finding {
        level: Level::Warning,
        code: text("code"),
        message: format!("{line}{}", text("message")),
        fix: text("fix"),
        parts: v["parts"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(Into::into)).collect(),
        at: None,
        pose: Default::default(),
    }
}

/// Counts what long built-in calls cost, and ends the run when it is too much.
fn spend(state: &Arc<Mutex<trouble::State>>, limit: Option<u64>) -> HostFunction {
    let state = state.clone();
    let (began, sum) = (ThreadClock::current_now(), Mutex::new(0.));
    HostFunction::new(move |args, _| {
        let mut sum = sum.lock().unwrap_or_else(|e| e.into_inner());
        *sum += args.get(1).and_then(HostValue::as_f64).unwrap_or(0.);
        let used = ThreadClock::current_now().zip(began).map_or(Duration::ZERO, |(now, from)| now.saturating_sub(from));
        let stop = *sum > MAX_WORK || limit.is_some_and(|ms| used >= Duration::from_millis(ms));
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            state.stopped = stop;
            state.long = (args.first().and_then(HostValue::as_str).unwrap_or_default().to_owned(), state.long.1 + 1);
        }
        if stop { Err(HostValue::Interrupt) } else { Ok(HostValue::Undefined) }
    })
}

/// The few things the prelude cannot do itself.
fn host(source: &Arc<Source>, state: &Arc<Mutex<trouble::State>>, given: &Value, segments: &Arc<Vec<trouble::Segment>>, spend: HostFunction) -> HostValue {
    let text = source.clone();
    let lines = source.lines();
    let seen = state.clone();
    let segments = segments.clone();
    let here = HostFunction::new(move |args, call| {
        let name = args.first().and_then(HostValue::as_str).unwrap_or_default();
        let at = call.location();
        if let Some(s) = at.and_then(|l| segments.iter().find(|s| s.holds(l.0))) {
            return HostValue::from_json(&json!({"library": s.name, "line": at.map_or(0, |l| l.0 - s.first)}));
        }
        let at = at.filter(|l| l.0 > FIRST && l.0 <= FIRST + lines).map(|l| (l.0 - FIRST, l.1));
        let Some(at) = at else { return HostValue::Null };
        // A chain of calls reports where the chain starts, so count links.
        let link = args.get(1).and_then(|p| {
            let field = |k| p.get(k).and_then(HostValue::as_f64);
            Some(if (field("l")? as u32, field("c")? as u32) == at { (field("n")? as i64).saturating_add(1) } else { 0 })
        });
        let site = source::Site { line: at.0, column: at.1, link: link.unwrap_or(-1), name: name.into() };
        let line = text.line_of(&site);
        seen.lock().unwrap_or_else(|e| e.into_inner()).last = Some(line);
        HostValue::from_json(&json!({"l": site.line, "c": site.column, "n": site.link, "line": line, "name": name}))
    });
    let near = HostFunction::new(|args, _| {
        let text = |i: usize| args.get(i).and_then(HostValue::as_str).unwrap_or_default().to_owned();
        let options = args.get(2).and_then(HostValue::to_json).unwrap_or_default();
        let options: Vec<&str> = options.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        words::near(&text(0), &text(1), &options).map_or(HostValue::Null, |w| HostValue::from(w.to_owned()))
    });
    let letter = HostFunction::new(|args, _| {
        let c = args.first().and_then(HostValue::as_str).and_then(|s| s.chars().next());
        HostValue::from_json(&json!(c.is_some_and(crate::kernel::finish::draws)))
    });
    let seen = state.clone();
    let ready = HostFunction::new(move |args, _| {
        let list = |i: usize| {
            let v = args.get(i).and_then(HostValue::to_json).unwrap_or_default();
            v.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(Into::into)).collect()
        };
        let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
        (s.functions, s.methods) = (list(0), list(1));
        HostValue::Undefined
    });
    let given = given.clone();
    HostValue::object([
        ("here", here.into()),
        ("near", near.into()),
        ("letter", letter.into()),
        ("ready", ready.into()),
        ("spend", spend.into()),
        ("given", HostFunction::new(move |_, _| HostValue::from_json(&given)).into()),
        ("guard", HostFunction::direct(|c, a| c.host_items(a.get(0), a.get(1), Val::undefined())).into()),
    ])
}

