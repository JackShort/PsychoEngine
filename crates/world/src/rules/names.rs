//! Refuses the names a gameplay script may not use.
//!
//! The check reads the source that is compiled, with the parser the script
//! compiler uses. Every token is checked except string and template text, so
//! `${}` and lowered JSX expressions are covered and quoted text and comments
//! are free. Text only matters where it can act as a name: as a property key,
//! or as one of the names that lead from any value to objects the VM shares.
//! A key assembled at run time cannot be seen here, so everything the VM
//! shares between calls is also made read-only before the script runs. Writes
//! to it that can be seen are refused with their place.

#[path = "unseen.rs"]
mod unseen;
use super::Source;
use crate::Result;
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{Kind, ParseOptions, Parser, config::TokensParserConfig};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

const FORBIDDEN: &[&str] = &[
    "Date", "crypto", "random", "globalThis", "eval", "Function", "constructor", "prototype",
    "__proto__", "import", "export", "console", "Promise", "async", "await", "RegExp", "Atomics",
    "WebAssembly", "SharedArrayBuffer", "setTimeout",
];
/// The other names are globals or keywords, which no string can reach, or
/// `random`, which the VM refuses to run.
const SHARED: &[&str] = &["constructor", "prototype", "__proto__"];
const LONGEST: usize = 17;
/// Only the linker may write these. No string can reach them.
const INTERNAL: &[&str] = &["__engineLibrary", "__engineMissing", "__engineFreeze", "__engineKit"];

/// The message for a refused name, at a byte of the script.
pub(crate) fn refused(script: &(impl Source + ?Sized), at: usize, what: &str) -> String {
    let place = script.locate(at).map_or_else(String::new, |v| v + " ");
    format!("{place}unsupported gameplay identifier {what}")
}
/// Why the compiler refused a script, with the place in the author's file.
/// `import`, `export` and `await` are often syntax errors before any check.
pub(super) fn compile_error(script: &(impl Source + ?Sized), wrapped: &str, head: usize, d: psychoscript::Diagnostic) -> String {
    let at = d.location.and_then(|(line, column)| {
        let start = wrapped.split_inclusive('\n').take(line as usize - 1).map(str::len).sum::<usize>();
        let line = wrapped.get(start..)?;
        let at = start + line.char_indices().nth(column as usize - 1).map_or(line.len(), |(i, _)| i);
        at.checked_sub(head).filter(|at| *at <= script.text().len())
    });
    let Some((at, place)) = at.and_then(|at| Some((at, script.locate(at)?))) else {
        return super::error(d);
    };
    let (before, after) = script.text().split_at(at);
    let word = words(after).next().unwrap_or_default();
    if FORBIDDEN.contains(&word) {
        return refused(script, at, word);
    }
    // In `await call()` the compiler stops at `call`. A comment cannot end in
    // the word here, since the code goes on in the same line.
    let before = before.trim_end_matches([' ', '\t']);
    if before.len() < at && words(before).next_back() == Some("await") {
        return refused(script, before.len() - "await".len(), "await");
    }
    format!("{place} {}: {}", d.kind, d.message_lossy())
}
fn words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
}

/// What a script reaches without naming it: by syntax, through a value it holds
/// or an error it catches, and the engine's own functions.
const ALWAYS_SHARED: &str = "Object.getPrototypeOf(Object),Object,Array,String,Number,Boolean,BigInt,Symbol,RegExp,Iterator,Promise,Map,Set,\
Error,TypeError,RangeError,SyntaxError,ReferenceError,EvalError,URIError,AggregateError,\
function*(){},(function*(){})(),[].values(),[].values().map(x=>x),Iterator.from({next(){}}),\
''[Symbol.iterator](),'a'.matchAll(/a/g),new Map().keys(),new Set().keys(),\
__engineTelemetry,__engineScene,__engineWorld,__engineFreeze,__engineUiRead,__engineUiWrite";
/// Globals that are not objects, or that `check` keeps out of reach.
const NOT_LOCKED: &[&str] = &["undefined", "NaN", "Infinity", "require", "Date", "console", "crypto", "Function"];
/// Globals that give out one another's objects.
const BYTES: &[&str] = &["Array", "Buffer", "DataView", "TextEncoder", "TextDecoder"];
const LINKS: &[&str] = &["URL", "URLSearchParams"];

/// Make what the VM shares between calls read-only, so that a script can keep
/// no value there. Any other global must be named in `source` to be reached.
/// Runs once when the module loads, on one line so that script line numbers
/// stay the same. An object can still override what it inherits.
pub(super) fn lock_builtins(source: &str) -> String {
    let named: std::collections::HashSet<_> = words(source).collect();
    let family = |name: &str| {
        BYTES.iter().any(|b| name.ends_with(b) && name != "Array").then_some(0).or(LINKS.contains(&name).then_some(1))
    };
    let families: std::collections::HashSet<_> = named.iter().filter_map(|n| family(n)).collect();
    let mut shared = String::from(ALWAYS_SHARED);
    for name in psychoscript::global_names() {
        if !NOT_LOCKED.contains(name) && (named.contains(name) || family(name).is_some_and(|f| families.contains(&f))) {
            shared.push(',');
            shared.push_str(name);
        }
    }
    if families.contains(&1) {
        shared.push_str(",new URLSearchParams().keys()");
    }
    if named.contains("Headers") {
        shared.push_str(",new Headers().keys()");
    }
    // A built-in that is no constructor holds only its name and length, so it
    // needs no walk. `isFrozen` also passes over what is not an object.
    format!(
        "{{const {{freeze,isFrozen,hasOwn,getPrototypeOf,getOwnPropertyDescriptors,getOwnPropertySymbols,values}}=Object,\
all=[{shared}],own=all.length,add=d=>all.push(d.value,d.get,d.set);\
for(let i=0;i<all.length;i++){{const o=all[i];if(isFrozen(o))continue;freeze(o);\
if(i>=own&&typeof o==='function'&&!hasOwn(o,'prototype'))continue;\
all.push(getPrototypeOf(o));const every=getOwnPropertyDescriptors(o);for(const d of values(every))add(d);\
for(const k of getOwnPropertySymbols(o))add(every[k])}}}}"
    )
}

/// Run a walk over a syntax tree of `source` with room for its deepest nesting.
pub(crate) fn with_stack<T: Send>(source: &str, f: impl FnOnce() -> T + Send) -> Result<T> {
    // The compiler's own allowance: at most 65536 levels, by build profile.
    let level = if cfg!(debug_assertions) { 16 << 10 } else { 1 << 10 };
    let stack = source.len().min(1 << 16) * level + (1 << 20);
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn_scoped(s, f)
            .map_err(|e| format!("gameplay name check: {e}"))?
            .join()
            .map_err(|_| "gameplay name check failed".to_string())
    })
}

/// Check `script`, which starts at `head` in `source`. That has already compiled.
pub(super) fn check(script: &(impl Source + ?Sized), source: &str, head: usize) -> Result<()> {
    with_stack(source, || parse_and_check(script, source, head))?
}

fn parse_and_check(script: &(impl Source + ?Sized), source: &str, head: usize) -> Result<()> {
    let own = head..head + script.text().len();
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .with_config(TokensParserConfig)
        .parse();
    for token in &parsed.tokens {
        let range = token.start() as usize..token.end() as usize;
        if !own.contains(&range.start)
            || matches!(
                token.kind(),
                Kind::Str
                    | Kind::NoSubstitutionTemplate
                    | Kind::TemplateHead
                    | Kind::TemplateMiddle
                    | Kind::TemplateTail
            )
        {
            continue;
        }
        let start = range.start - head;
        let text = &source[range];
        for word in words(text) {
            let at = start + (word.as_ptr() as usize - text.as_ptr() as usize);
            if FORBIDDEN.contains(&word)
                || INTERNAL.contains(&word) && script.linked() && script.locate(at).is_some()
            {
                return Err(refused(script, at, word));
            }
        }
        // An escape can spell any name, including the internal ones.
        if token.kind() != Kind::RegExp && text.contains('\\') {
            return Err(refused(script, start, &format!("{text}: write it without escapes")));
        }
    }
    // The compiler reads some sources in a second way that this one does not.
    if parsed.fatal_error || parsed.diagnostics.errors().next().is_some() {
        return Err("unsupported gameplay syntax".into());
    }
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(&parsed.program).semantic;
    let shown = |at| script.shown((at as usize).wrapping_sub(head));
    let mut uses = Uses { own: head as u32.., shown: &shown, semantic: &semantic, first: None };
    uses.visit_program(&parsed.program);
    let Some((at, refusal)) = uses.first else {
        return match script.actor_view() {
            Some(view) => unseen::check(script, &parsed.program, &semantic, head, view),
            None => Ok(()),
        };
    };
    let at = at as usize - head;
    Err(match refusal {
        Refusal::Name(what) => refused(script, at, &what),
        Refusal::State(what) => script.locate(at).map_or_else(String::new, |v| v + " ") + &what,
    })
}

enum Refusal {
    Name(String),
    /// The whole message.
    State(String),
}
struct Uses<'s, 'a> {
    /// Past the engine's own start.
    own: std::ops::RangeFrom<u32>,
    shown: &'s dyn Fn(u32) -> bool,
    semantic: &'s Semantic<'a>,
    /// The first refused use, and where it starts.
    first: Option<(u32, Refusal)>,
}
impl<'a> Uses<'_, 'a> {
    fn refuse(&mut self, e: &Expression<'_>, names: &[&str], place: &str) {
        if let Some(text) = constant(e, LONGEST)
            && names.contains(&text.as_str())
        {
            self.report(e.span().start, Refusal::Name(format!("{text} as {place}")));
        }
    }
    fn report(&mut self, at: u32, refusal: Refusal) {
        if self.own.contains(&at) {
            self.first.get_or_insert((at, refusal));
        }
    }
    /// What a write to `object` would change, when that is a built-in.
    fn change(&mut self, at: u32, object: &Expression<'a>, key: Option<&str>) {
        if let Some(name) = self.builtin(object, 8) {
            let name = key.map_or(name.clone(), |k| format!("{name}.{k}"));
            self.report(at, Refusal::State(format!(
                "cannot change {name}: built-ins are read-only, since a value kept there is lost on seek, \
                 replay and load. Put helpers in a const or a library, and values that change in state"
            )));
        }
    }
    fn write(&mut self, at: u32, target: &MemberExpression<'a>) {
        let key = target.static_property_name();
        self.change(at, target.object(), key.as_ref().and_then(|k| k.as_str()));
    }
    /// The name of the built-in that `e` is, through constants. The VM stops
    /// the writes that this cannot see.
    fn builtin(&self, e: &Expression<'a>, depth: usize) -> Option<String> {
        let depth = depth.checked_sub(1)?;
        match e {
            Expression::Identifier(id) => {
                let scoping = self.semantic.scoping();
                let Some(symbol) = scoping.get_reference(id.reference_id()).symbol_id() else {
                    return psychoscript::global_names().contains(&id.name.as_str()).then(|| id.name.to_string());
                };
                match self.semantic.symbol_declaration(symbol).kind() {
                    AstKind::VariableDeclarator(v) if scoping.symbol_flags(symbol).is_const_variable() => {
                        v.id.is_binding_identifier().then_some(())?;
                        self.builtin(v.init.as_ref()?, depth)
                    }
                    _ => None,
                }
            }
            Expression::StaticMemberExpression(m) => {
                let object = match &m.object {
                    Expression::ArrayExpression(_) => "Array".into(),
                    Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => "String".into(),
                    object => self.builtin(object, depth)?,
                };
                Some(format!("{object}.{}", m.property.name))
            }
            _ => None,
        }
    }
}
impl<'a> Visit<'a> for Uses<'_, 'a> {
    fn visit_expression(&mut self, e: &Expression<'a>) {
        // A script can read shown text back and use it as a key, but no more
        // than one assembled at run time, which leads nowhere.
        if !(self.shown)(e.span().start) {
            self.refuse(e, SHARED, "a whole string");
        }
        walk::walk_expression(self, e);
    }
    fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
        self.refuse(&e.expression, FORBIDDEN, "a quoted key");
        walk::walk_computed_member_expression(self, e);
    }
    fn visit_property_key(&mut self, key: &PropertyKey<'a>) {
        if let Some(e) = key.as_expression() {
            self.refuse(e, FORBIDDEN, "a quoted key");
        }
        walk::walk_property_key(self, key);
    }
    /// The VM's own `require` hands out any global by name, and objects that
    /// live as long as the VM. A script may still declare the name.
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if id.name == "require" && self.semantic.is_reference_to_global_variable(id) {
            self.report(id.span.start, Refusal::Name("require".into()));
        }
    }
    /// Each tagged template passes its function the same array every time.
    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        if self.builtin(&t.tag, 8).as_deref() != Some("String.raw") {
            self.report(t.span.start, Refusal::State(
                "cannot use a tagged template other than String.raw: call the function with the text instead".into(),
            ));
        }
        walk::walk_tagged_template_expression(self, t);
    }
    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        if let Some(target) = e.left.as_member_expression() {
            self.write(e.span.start, target);
        }
        walk::walk_assignment_expression(self, e);
    }
    fn visit_update_expression(&mut self, e: &UpdateExpression<'a>) {
        if let Some(target) = e.argument.as_member_expression() {
            self.write(e.span.start, target);
        }
        walk::walk_update_expression(self, e);
    }
    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Delete
            && let Some(target) = e.argument.as_member_expression()
        {
            self.write(e.span.start, target);
        }
        walk::walk_unary_expression(self, e);
    }
    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Some(object) = e.arguments.first().and_then(Argument::as_expression)
            && let Some("Object.assign" | "Object.defineProperty" | "Object.defineProperties" | "Object.setPrototypeOf") =
                self.builtin(&e.callee, 8).as_deref()
        {
            self.change(e.span.start, object, None);
        }
        walk::walk_call_expression(self, e);
    }
}

/// What a linked interface keeps outside its functions, as a function `__held` that gives it out:
/// first what the script wrote down itself, then what calls returned. The engine finds out with
/// it whether handlers changed something there. `None` if they could without being seen.
/// `author` is where the script itself starts.
pub fn holdings(source: &str, author: usize) -> Option<String> {
    with_stack(source, || find_holdings(source, author)).ok()?
}
fn find_holdings(source: &str, author: usize) -> Option<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions { allow_return_outside_function: true, ..ParseOptions::default() })
        .parse();
    if parsed.fatal_error {
        return None;
    }
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(&parsed.program).semantic;
    let own = author as u32..;
    let mut lists = [vec![], vec![]];
    for statement in parsed.program.body.iter().filter(|s| own.contains(&s.span().start)) {
        match statement {
            Statement::EmptyStatement(_) => {}
            Statement::FunctionDeclaration(f) => lists[0].push(f.id.as_ref()?.name.as_str()),
            Statement::VariableDeclaration(v) => {
                for d in &v.declarations {
                    let mut calls = Calls(!v.kind.is_const());
                    if let Some(e) = &d.init {
                        calls.visit_expression(e);
                    }
                    let BindingPattern::BindingIdentifier(id) = &d.id else { return None };
                    lists[usize::from(calls.0)].push(id.name.as_str());
                }
            }
            _ => return None,
        }
    }
    // Nobody may put another function in the place of one, nor touch the engine's own part.
    let scoping = semantic.scoping();
    let mut hidden = Hidden { own: own.clone(), semantic: &semantic, found: false };
    for symbol in scoping.symbol_ids() {
        if scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
            && (!own.contains(&scoping.symbol_span(symbol).start) || scoping.symbol_flags(symbol).is_function())
        {
            hidden.found |= scoping
                .get_resolved_references(symbol)
                .any(|r| r.is_write() && own.contains(&semantic.reference_span(r).start));
        }
    }
    hidden.visit_program(&parsed.program);
    let [wrote, called] = lists.map(|names| names.join(","));
    (!hidden.found).then(|| format!("function __held(){{return [[{wrote}],[{called}]]}}"))
}
/// Whether an expression calls something at once.
struct Calls(bool);
impl<'a> Visit<'a> for Calls {
    fn visit_call_expression(&mut self, _: &CallExpression<'a>) {
        self.0 = true;
    }
    fn visit_new_expression(&mut self, _: &NewExpression<'a>) {
        self.0 = true;
    }
    fn visit_tagged_template_expression(&mut self, _: &TaggedTemplateExpression<'a>) {
        self.0 = true;
    }
    fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}
/// Finds ways to keep a value where `__held` does not show it.
struct Hidden<'s, 'a> {
    own: std::ops::RangeFrom<u32>,
    semantic: &'s Semantic<'a>,
    found: bool,
}
impl Hidden<'_, '_> {
    /// Names of ways to give an object fields that nobody sees, or another prototype.
    fn way(name: &str) -> bool {
        matches!(
            name,
            "defineProperty" | "defineProperties" | "setPrototypeOf" | "seal" | "preventExtensions"
                | "__defineGetter__" | "__defineSetter__" | "callee" | "caller"
        )
    }
}
impl<'a> Visit<'a> for Hidden<'_, 'a> {
    fn visit_class(&mut self, class: &Class<'a>) {
        self.found |= self.own.contains(&class.span.start);
    }
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        self.found |= p.kind != PropertyKind::Init && self.own.contains(&p.span.start);
        walk::walk_object_property(self, p);
    }
    fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
        let name = e.property.name.as_str();
        let own = self.own.contains(&e.span.start);
        self.found |= own && Self::way(name);
        if let Expression::Identifier(id) = &e.object
            && id.name == "Object"
            && matches!(name, "keys" | "values" | "entries" | "fromEntries" | "assign" | "freeze" | "hasOwn" | "is" | "isFrozen")
        {
            return;
        }
        walk::walk_static_member_expression(self, e);
    }
    fn visit_expression(&mut self, e: &Expression<'a>) {
        // Any other name could be made of parts, but only on purpose.
        if self.own.contains(&e.span().start) && constant(e, LONGEST).is_some_and(|text| Self::way(&text)) {
            self.found = true;
        }
        walk::walk_expression(self, e);
    }
    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        self.found |= self.own.contains(&p.span.start) && p.key.static_name().is_some_and(|n| n.as_str().is_some_and(Self::way));
        walk::walk_binding_property(self, p);
    }
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if !self.own.contains(&id.span.start) {
            return;
        }
        let name = id.name.as_str();
        self.found |= name.starts_with("__") && name != "__jsx"
            || self.semantic.is_reference_to_global_variable(id)
                && matches!(name, "Object" | "Proxy" | "Reflect" | "Symbol" | "WeakRef" | "FinalizationRegistry" | "require" | "arguments");
    }
}

/// The text of an expression made only of literal pieces, up to `room` bytes.
fn constant(e: &Expression<'_>, room: usize) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => s.value.as_str().filter(|s| s.len() <= room).map(str::to_owned),
        Expression::TemplateLiteral(t) => {
            let mut out = String::new();
            for (i, part) in t.quasis.iter().enumerate() {
                out.push_str(part.value.cooked?.as_str()?);
                if let Some(e) = t.expressions.get(i) {
                    out.push_str(&constant(e, room.checked_sub(out.len())?)?);
                }
            }
            (out.len() <= room).then_some(out)
        }
        Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
            let right = constant(&b.right, room)?;
            Some(constant(&b.left, room - right.len())? + &right)
        }
        _ => None,
    }
}
