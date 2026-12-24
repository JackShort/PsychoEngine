//! Refuses a read of an actor's field that `play.actorView` leaves out.
//!
//! It follows the frame of `step(f)` through constants, as in `const p = f.actors[id]`, and through
//! `const {translation, mass} = f.actors.hero`. What it cannot follow it lets pass. Such a field is
//! absent when the script runs.

use super::Source;
use crate::{Result, sdk::ActorView};
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SymbolId};
use std::collections::BTreeSet;

pub(super) fn check<'a>(
    script: &(impl Source + ?Sized),
    program: &Program<'a>,
    semantic: &Semantic<'a>,
    head: usize,
    view: &ActorView,
) -> Result<()> {
    let mut steps = Steps::default();
    steps.visit_program(program);
    let mut reads = Reads { semantic, frames: steps.0, view, written: BTreeSet::new(), left_out: vec![] };
    reads.visit_program(program);
    // A script may keep something of its own on an actor for the rest of the call.
    let Some((at, field)) = reads.left_out.iter().find(|(_, field)| !reads.written.contains(field)) else {
        return Ok(());
    };
    let place = (*at as usize).checked_sub(head).and_then(|at| script.locate(at)).map_or_else(String::new, |v| v + " ");
    Err(format!("{place}actors have no {field} here: add \"{field}\" to game.play.actorView.fields"))
}

fn named(key: &PropertyKey<'_>, name: &str) -> bool {
    key.static_name().as_ref().and_then(|k| k.as_str()) == Some(name)
}

/// The first parameter of each function with the name `step`.
#[derive(Default)]
struct Steps(Vec<SymbolId>);
impl Steps {
    fn take(&mut self, parameters: &FormalParameters<'_>) {
        if let Some(BindingPattern::BindingIdentifier(frame)) = parameters.items.first().map(|p| &p.pattern) {
            self.0.extend(frame.symbol_id.get());
        }
    }
    fn value(&mut self, e: &Expression<'_>) {
        match e {
            Expression::FunctionExpression(f) => self.take(&f.params),
            Expression::ArrowFunctionExpression(f) => self.take(&f.params),
            _ => {}
        }
    }
}
impl<'a> Visit<'a> for Steps {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_semantic::ScopeFlags) {
        if f.id.as_ref().is_some_and(|id| id.name == "step") {
            self.take(&f.params);
        }
        walk::walk_function(self, f, flags);
    }
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        if named(&p.key, "step") {
            self.value(&p.value);
        }
        walk::walk_object_property(self, p);
    }
    fn visit_variable_declarator(&mut self, v: &VariableDeclarator<'a>) {
        if v.id.get_identifier_name().is_some_and(|name| name == "step")
            && let Some(e) = &v.init
        {
            self.value(e);
        }
        walk::walk_variable_declarator(self, v);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Frame,
    Actors,
    Actor,
}
struct Reads<'s, 'a> {
    semantic: &'s Semantic<'a>,
    frames: Vec<SymbolId>,
    view: &'s ActorView,
    written: BTreeSet<String>,
    left_out: Vec<(u32, String)>,
}
impl<'a> Reads<'_, 'a> {
    /// What part of a frame an expression is.
    fn part(&self, e: &Expression<'a>, depth: usize) -> Option<Part> {
        let depth = depth.checked_sub(1)?;
        let within = |object, name: Option<&str>| match (self.part(object, depth)?, name) {
            (Part::Frame, Some("actors")) => Some(Part::Actors),
            (Part::Actors, _) => Some(Part::Actor),
            _ => None,
        };
        match e {
            Expression::Identifier(id) => {
                let scoping = self.semantic.scoping();
                let symbol = scoping.get_reference(id.reference_id()).symbol_id()?;
                if self.frames.contains(&symbol) {
                    return Some(Part::Frame);
                }
                let AstKind::VariableDeclarator(v) = self.semantic.symbol_declaration(symbol).kind() else {
                    return None;
                };
                scoping.symbol_flags(symbol).is_const_variable().then_some(())?;
                let whole = v.init.as_ref()?;
                match &v.id {
                    BindingPattern::BindingIdentifier(_) => self.part(whole, depth),
                    // const {actors} = f
                    BindingPattern::ObjectPattern(names) if self.part(whole, depth) == Some(Part::Frame) => names
                        .properties
                        .iter()
                        .find(|p| {
                            matches!(&p.value, BindingPattern::BindingIdentifier(b) if b.symbol_id.get() == Some(symbol))
                                && named(&p.key, "actors")
                        })
                        .map(|_| Part::Actors),
                    _ => None,
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => within(&m.object, Some(m.property.name.as_str())),
                ChainElement::ComputedMemberExpression(m) => within(&m.object, None),
                _ => None,
            },
            Expression::StaticMemberExpression(m) => within(&m.object, Some(m.property.name.as_str())),
            Expression::ComputedMemberExpression(m) => within(&m.object, None),
            _ => None,
        }
    }
    fn read(&mut self, at: u32, field: &str) {
        if ActorView::knows(field) && !self.view.shows(field) {
            self.left_out.push((at, field.into()));
        }
    }
}
impl<'a> Visit<'a> for Reads<'_, 'a> {
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if self.part(&m.object, 12) == Some(Part::Actor) {
            self.read(m.property.span.start, &m.property.name);
        }
        walk::walk_static_member_expression(self, m);
    }
    fn visit_variable_declarator(&mut self, v: &VariableDeclarator<'a>) {
        if let (BindingPattern::ObjectPattern(names), Some(whole)) = (&v.id, &v.init)
            && self.part(whole, 12) == Some(Part::Actor)
        {
            for p in &names.properties {
                if let Some(field) = p.key.static_name().as_ref().and_then(|k| k.as_str()) {
                    self.read(p.span.start, field);
                }
            }
        }
        walk::walk_variable_declarator(self, v);
    }
    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        if let Some(MemberExpression::StaticMemberExpression(m)) = e.left.as_member_expression()
            && self.part(&m.object, 12) == Some(Part::Actor)
        {
            self.written.insert(m.property.name.to_string());
        }
        walk::walk_assignment_expression(self, e);
    }
}

#[cfg(test)]
mod tests {
    use crate::rules::{Program, cook_rules};
    use serde_json::json;

    #[test]
    fn a_read_of_a_field_left_out_is_named_with_its_place() {
        let cook = |body: &str| {
            let mut script = Program::script("game/main.psy", &format!("function step(f){{\n{body}\n}}\nreturn {{step}}"));
            script.actor_view = serde_json::from_value(json!({"fields": ["translation", "data"]})).unwrap();
            cook_rules(&script).map(drop)
        };
        for (body, field) in [
            ("return {state:f.actors.hero.velocity}", "velocity"),
            ("for(const id in f.actors)if(f.actors[id].grounded)return {}", "grounded"),
            ("const all=f.actors,p=all.hero;return {state:p?.mass}", "mass"),
            ("const {actors}=f;return {state:actors['hero']?.seconds}", "seconds"),
            ("const {translation,clip:c}=f.actors.hero;return {state:c}", "clip"),
        ] {
            let told = cook(body).unwrap_err();
            let column = body.find(field).unwrap() + 1;
            let want = format!(
                "game/main.psy:2:{column} actors have no {field} here: add \"{field}\" to game.play.actorView.fields"
            );
            assert_eq!(told, want, "{body}");
        }
        for body in [
            // Named, the engine's own, or not a field of an actor.
            "const p=f.actors.hero;return {state:[p.translation,p.data.speed,p.handle,p.mine]}",
            // Its own place for a value, and an object of its own that has the same names.
            "const p=f.actors.hero;p.seconds=1;const actors={hero:{velocity:[0,0,0]}};return {state:[p.seconds,actors.hero.velocity]}",
            // Behind a function nobody can tell.
            "const mass=p=>p.mass;return {state:mass(f.actors.hero)??0}",
        ] {
            assert_eq!(cook(body), Ok(()), "{body}");
        }
        // Without a view every field is there.
        cook_rules("function step(f){return {state:f.actors.hero.velocity}}\nreturn {step}").unwrap();
    }
}
