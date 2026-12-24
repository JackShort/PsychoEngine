//! Whether a library could keep state through what it builds while loading.
//!
//! A cached library loads once per VM and then only its functions run. Its
//! bindings are frozen, but freezing does not reach a variable inside a
//! closure, the position of an iterator or a regular expression, or a function
//! behind an accessor. So the code that runs while loading may only build plain
//! data. Anything else gives the library a fresh scope on every call, which is
//! always right and only slower.
//!
//! For the same reason a cached library never loads another one while it loads.
//! The steps of the other one would count for it, but only in a VM that does not
//! have that one yet.

use crate::rules::with_stack;
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use std::collections::HashSet;

pub(super) fn may_keep_state(script: &str) -> bool {
    with_stack(script, || parsed(script)).unwrap_or(true)
}

fn parsed(script: &str) -> bool {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, script, SourceType::mjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .parse();
    if parsed.fatal_error || parsed.diagnostics.errors().next().is_some() {
        return true;
    }
    // The classifier reads tokens, so it misses a statement after a line break.
    let declares = |s: &Statement| match s {
        Statement::VariableDeclaration(d) => d.kind == VariableDeclarationKind::Const,
        Statement::FunctionDeclaration(_) | Statement::ForOfStatement(_) => true,
        Statement::EmptyStatement(_) | Statement::ReturnStatement(_) => true,
        _ => false,
    };
    if !parsed.program.body.iter().all(declares) {
        return true;
    }
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(&parsed.program).semantic;
    let scoping = semantic.scoping();
    // A function's name can be given another value, by any kind of assignment.
    if scoping.symbol_ids().any(|s| {
        scoping.symbol_flags(s).is_function()
            && scoping.symbol_scope_id(s) == scoping.root_scope_id()
            && scoping.get_resolved_references(s).any(|r| r.is_write())
    }) {
        return true;
    }
    let mut writes = Writes { semantic: &semantic, found: false };
    writes.visit_program(&parsed.program);
    if writes.found {
        return true;
    }
    let mut load = Load { semantic: &semantic, inside: 0, call: 0, checked: HashSet::new(), stateful: false };
    load.visit_program(&parsed.program);
    load.stateful
}

/// Finds writes to a property of a top-level function. Freezing would turn them
/// into errors.
struct Writes<'s, 'a> {
    semantic: &'s Semantic<'a>,
    found: bool,
}
impl<'a> Writes<'_, 'a> {
    fn to(&mut self, mut e: &Expression<'a>) {
        while let Some(m) = e.as_member_expression() {
            e = m.object();
        }
        if let Expression::Identifier(id) = e {
            let scoping = self.semantic.scoping();
            self.found |= scoping.get_reference(id.reference_id()).symbol_id().is_some_and(|s| {
                scoping.symbol_flags(s).is_function() && scoping.symbol_scope_id(s) == scoping.root_scope_id()
            });
        }
    }
}
impl<'a> Visit<'a> for Writes<'_, 'a> {
    fn visit_simple_assignment_target(&mut self, t: &SimpleAssignmentTarget<'a>) {
        if let Some(m) = t.as_member_expression() {
            self.to(m.object());
        }
        walk::walk_simple_assignment_target(self, t);
    }
    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Delete {
            self.to(&e.argument);
        }
        walk::walk_unary_expression(self, e);
    }
    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Some(m) = e.callee.as_member_expression()
            && matches!(m.static_property_name().as_ref().and_then(|k| k.as_str()),
                Some("assign" | "defineProperty" | "defineProperties" | "setPrototypeOf"))
            && let Some(target) = e.arguments.first().and_then(Argument::as_expression)
        {
            self.to(target);
        }
        walk::walk_call_expression(self, e);
    }
}

/// Walks the code that runs while loading. A function's body belongs to that
/// only when something called while loading might run it.
struct Load<'s, 'a> {
    semantic: &'s Semantic<'a>,
    /// Levels of functions that run while loading.
    inside: usize,
    /// Levels of calls that run while loading.
    call: usize,
    /// Bindings that such a call can reach.
    checked: HashSet<SymbolId>,
    stateful: bool,
}
impl<'a> Load<'_, 'a> {
    /// Enter a function. One made by a call may close over that call's scope.
    fn runs(&mut self) -> bool {
        self.stateful |= self.inside > 0;
        self.call > 0 && !self.stateful
    }
    fn reach(&mut self, id: &IdentifierReference<'a>) {
        let scoping = self.semantic.scoping();
        let Some(symbol) = scoping.get_reference(id.reference_id()).symbol_id() else {
            return;
        };
        if scoping.symbol_scope_id(symbol) != scoping.root_scope_id() || !self.checked.insert(symbol) {
            return;
        }
        // Look at the binding as something that this call may run.
        let inside = std::mem::take(&mut self.inside);
        match self.semantic.symbol_declaration(symbol).kind() {
            AstKind::Function(f) => self.visit_function(f, ScopeFlags::Function),
            AstKind::VariableDeclarator(v) => self.visit_variable_declarator(v),
            _ => self.stateful = true,
        }
        self.inside = inside;
    }
    fn global<'e>(&self, e: &'e Expression<'a>) -> Option<&'e str> {
        match e {
            Expression::Identifier(id) if self.semantic.is_reference_to_global_variable(id) => Some(id.name.as_str()),
            _ => None,
        }
    }
    /// Calls that only give data when they are given data. The globals that
    /// loading may name at all are checked where they are named.
    fn plain(&self, callee: &Expression<'a>) -> bool {
        match callee {
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => true,
            Expression::Identifier(id) => {
                !self.semantic.is_reference_to_global_variable(id) || id.name != "Object"
            }
            Expression::StaticMemberExpression(m) => {
                let name = m.property.name.as_str();
                self.global(&m.object).is_some_and(|object| data_member(object, name))
                    || matches!(
                        name,
                        "map" | "filter" | "slice" | "concat" | "join" | "split" | "flat" | "flatMap" | "reduce"
                            | "reduceRight" | "forEach" | "find" | "findIndex" | "some" | "every" | "includes"
                            | "indexOf" | "lastIndexOf" | "reverse" | "sort" | "toReversed" | "toSorted" | "fill"
                            | "push" | "pop" | "shift" | "unshift" | "splice" | "at" | "trim" | "padStart"
                            | "padEnd" | "repeat" | "replace" | "replaceAll" | "startsWith" | "endsWith" | "toString"
                            | "toFixed" | "toUpperCase" | "toLowerCase" | "charAt" | "charCodeAt"
                    )
            }
            _ => false,
        }
    }
}
impl<'a> Visit<'a> for Load<'_, 'a> {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        if self.runs() {
            // Calling a generator gives an iterator.
            self.stateful |= f.generator;
            self.inside += 1;
            walk::walk_function(self, f, flags);
            self.inside -= 1;
        }
    }
    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        if self.runs() {
            self.inside += 1;
            walk::walk_arrow_function_expression(self, f);
            self.inside -= 1;
        }
    }
    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        self.stateful |= !self.plain(&e.callee);
        self.call += 1;
        walk::walk_call_expression(self, e);
        self.call -= 1;
    }
    fn visit_member_expression(&mut self, m: &MemberExpression<'a>) {
        let key = m.static_property_name();
        let name = key.as_ref().and_then(|k| k.as_str()).unwrap_or("");
        // Under another name, these would hide what a call gives.
        self.stateful |= match self.global(m.object()) {
            Some(object) => !data_member(object, name),
            None => matches!(name, "keys" | "values" | "entries" | "matchAll" | "bind" | "call" | "apply"),
        };
        walk::walk_member_expression(self, m);
    }
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.stateful |= self.semantic.is_reference_to_global_variable(id)
            && !matches!(
                id.name.as_str(),
                "Math" | "JSON" | "Object" | "Array" | "String" | "Number" | "Boolean" | "parseInt" | "parseFloat"
                    | "isNaN" | "isFinite" | "undefined" | "NaN" | "Infinity"
            );
        if self.call > 0 {
            self.reach(id);
        }
    }
    /// The names in a loop stand for what it goes through.
    fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
        self.call += 1;
        walk::walk_for_of_statement(self, s);
        self.call -= 1;
    }
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        // Freezing follows plain named properties only.
        self.stateful |= p.kind != PropertyKind::Init || p.computed;
        // `"" + object` runs these, and no call is to be seen.
        self.stateful |= p.key.static_name().is_some_and(|k| matches!(k.as_str(), Some("toString" | "valueOf")));
        walk::walk_object_property(self, p);
    }
    fn visit_reg_exp_literal(&mut self, _: &RegExpLiteral<'a>) {
        self.stateful = true;
    }
    fn visit_new_expression(&mut self, _: &NewExpression<'a>) {
        self.stateful = true;
    }
    fn visit_class(&mut self, _: &Class<'a>) {
        self.stateful = true;
    }
    fn visit_tagged_template_expression(&mut self, _: &TaggedTemplateExpression<'a>) {
        self.stateful = true;
    }
}

/// Members of the globals that only give data when they are given data.
fn data_member(object: &str, name: &str) -> bool {
    match object {
        "Math" | "Number" | "JSON" => true,
        "Object" => matches!(name, "freeze" | "keys" | "values" | "entries" | "fromEntries" | "assign"),
        "Array" => matches!(name, "from" | "of" | "isArray"),
        "String" => name == "fromCharCode",
        _ => false,
    }
}
