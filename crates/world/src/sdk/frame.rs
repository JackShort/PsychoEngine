//! What a call of the SDK hands to its script. The fields are listed once, in their order, and
//! written into the VM. Tools that look at a frame get the same fields as JSON.
use super::{Envelope, Handle, Set, Timer};
use crate::Result;
use crate::rules::{CallFrame, component, set, values};
use psychoscript::{HostCtx, Val};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Takes the fields of an object.
trait Fields {
    fn json(&mut self, key: &str, v: &Value) -> Result<()>;
    /// A list of values that are JSON already.
    fn list(&mut self, key: &str, v: &[Value]) -> Result<()>;
    fn put<T: Serialize + ?Sized>(&mut self, key: &str, v: &T) -> Result<()>;
}
struct InVm<'c, 'a> {
    c: &'c mut HostCtx<'a>,
    object: Val<'a>,
    /// How deep the values of the fields are.
    depth: usize,
}
impl Fields for InVm<'_, '_> {
    fn json(&mut self, key: &str, v: &Value) -> Result<()> {
        let v = component(self.c, v, self.depth)?;
        set(self.c, self.object, key, v)
    }
    fn list(&mut self, key: &str, v: &[Value]) -> Result<()> {
        let list = self.c.array_with_capacity(v.len());
        for v in v {
            let v = component(self.c, v, self.depth + 1)?;
            self.c.array_push(list, v).map_err(|e| self.c.format_val(e))?;
        }
        set(self.c, self.object, key, list)
    }
    fn put<T: Serialize + ?Sized>(&mut self, key: &str, v: &T) -> Result<()> {
        let v = values::value(self.c, v, self.depth)?;
        set(self.c, self.object, key, v)
    }
}
impl Fields for Map<String, Value> {
    fn json(&mut self, key: &str, v: &Value) -> Result<()> {
        self.insert(key.into(), v.clone());
        Ok(())
    }
    fn list(&mut self, key: &str, v: &[Value]) -> Result<()> {
        self.put(key, v)
    }
    fn put<T: Serialize + ?Sized>(&mut self, key: &str, v: &T) -> Result<()> {
        self.insert(key.into(), json!(v));
        Ok(())
    }
}

/// A binding of an actor.
pub(super) struct Bound<'a> {
    pub level: Option<&'a Value>,
    pub npc: Option<&'a Value>,
    pub me: &'a Handle,
    pub id: &'a str,
    pub binding: &'a str,
    pub params: Value,
    pub started: bool,
    pub active: bool,
    pub enabled: bool,
    pub scheduled: bool,
    pub contacts: &'a [Value],
    pub markers: Option<&'a Value>,
}
/// What the script sees of one owner.
pub(super) struct Row<'a> {
    pub owner: &'a str,
    pub entropy: u32,
    pub due: &'a [Timer],
    pub timers: Vec<&'a Timer>,
    pub messages: &'a [Envelope],
    pub results: Option<&'a Value>,
    pub state: &'a Value,
    pub version: u32,
    pub from_version: u32,
    pub streams: &'a super::Map<String, u32>,
    /// Nothing for the world.
    pub bound: Option<Bound<'a>>,
}
impl Row<'_> {
    fn fields(&self, out: &mut impl Fields) -> Result<()> {
        out.put("owner", self.owner)?;
        out.put("entropy", &self.entropy)?;
        out.put("due", self.due)?;
        out.put("timers", &self.timers)?;
        out.put("messages", self.messages)?;
        out.json("results", self.results.unwrap_or(&json!({})))?;
        let Some(b) = &self.bound else {
            out.json("state", self.state)?;
            out.put("streams", self.streams)?;
            out.put("fromVersion", &self.from_version)?;
            return out.put("version", &self.version);
        };
        for (key, view) in [("level", b.level), ("npc", b.npc)] {
            if let Some(view) = view {
                out.json(key, view)?;
            }
        }
        out.put("me", b.me)?;
        out.put("id", b.id)?;
        out.put("binding", b.binding)?;
        out.json("params", &b.params)?;
        out.json("state", self.state)?;
        out.put("version", &self.version)?;
        out.put("fromVersion", &self.from_version)?;
        out.put("started", &b.started)?;
        out.put("active", &b.active)?;
        out.put("enabled", &b.enabled)?;
        out.put("scheduled", &b.scheduled)?;
        out.list("contacts", b.contacts)?;
        out.json("markers", b.markers.unwrap_or(&json!([])))?;
        out.put("streams", self.streams)
    }
}

/// The module that a call is for.
pub(super) struct Module<'a> {
    pub name: &'a str,
    pub batch: bool,
    pub hooks: &'a Set<String>,
    /// Whether it may spawn from a pool. Then the kit asks for the free actors, one at a time.
    pub pooled: bool,
}
pub(super) struct Frame<'a> {
    /// Nothing for the world.
    pub module: Option<Module<'a>>,
    /// What all rows see.
    pub shared: Vec<(&'a str, &'a Value)>,
    /// The methods of the plugins that a module may use.
    pub plugins: Map<String, Value>,
    pub mode: &'a str,
    pub rows: Vec<Row<'a>>,
    /// The state of the game, for the call that returns the next one.
    pub state: Option<&'a crate::Lent<Value>>,
}
impl Frame<'_> {
    /// All fields but the rows, which stand at the end.
    fn head(&self, out: &mut impl Fields) -> Result<()> {
        if let Some(m) = &self.module {
            out.put("module", m.name)?;
            out.put("batch", &m.batch)?;
            out.put("hooks", m.hooks)?;
            out.json("free", &if m.pooled { Value::Null } else { json!({}) })?;
        }
        for (key, v) in &self.shared {
            out.json(key, v)?;
        }
        if !self.plugins.is_empty() {
            out.put("nativePlugins", &self.plugins)?;
        }
        out.put("mode", self.mode)
    }
    pub fn json(&self) -> Result<Value> {
        let mut frame = Map::new();
        self.head(&mut frame)?;
        let rows = self.rows.iter().map(|row| {
            let mut out = Map::new();
            row.fields(&mut out)?;
            Ok(Value::Object(out))
        });
        frame.insert("rows".into(), Value::Array(rows.collect::<Result<_>>()?));
        Ok(Value::Object(frame))
    }
}
impl CallFrame for Frame<'_> {
    fn rows(&self) -> Option<usize> {
        Some(self.rows.len())
    }
    fn owns(&self, id: &str) -> bool {
        self.rows.iter().any(|r| r.owner == id)
    }
    fn write<'a>(&self, c: &mut HostCtx<'a>) -> Result<Val<'a>> {
        let frame = c.object_with_capacity(self.shared.len() + 7);
        self.head(&mut InVm { c, object: frame, depth: 1 })?;
        let rows = c.array_with_capacity(self.rows.len());
        for row in &self.rows {
            let object = c.object_with_capacity(24);
            row.fields(&mut InVm { c, object, depth: 3 })?;
            c.array_push(rows, object).map_err(|e| c.format_val(e))?;
        }
        set(c, frame, "rows", rows)?;
        Ok(frame)
    }
    fn json(&self) -> Result<Value> {
        self.json()
    }
    fn state(&self) -> Option<&crate::Lent<Value>> {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rules, values::tests::same};

    #[test]
    fn a_script_gets_what_the_tools_see() {
        let timer = Timer { owner: "a/main".into(), key: "k".into(), due: 9, interval: 2, data: json!({"z":[1,{"b":null}],"a":0.1}) };
        let me = Handle { world: "w".into(), id: "a".into(), generation: 3 };
        let message = Envelope { tick: 1, sequence: 2, source: "s".into(), sender: Some(me.clone()), target: "a/main".into(), name: "n".into(), data: json!([]) };
        let (hooks, streams) = (Set::from(["onTick".to_owned()]), super::super::Map::from([("main".to_owned(), 7)]));
        let (state, level, contacts) = (json!({"n":1,"b":[true,"x"]}), json!({"id":"l"}), vec![json!({"normal":[0,1,0]}); 9]);
        let row = |bound| Row {
            owner: "a/main", entropy: u32::MAX, due: std::slice::from_ref(&timer), timers: vec![&timer, &timer],
            messages: std::slice::from_ref(&message), results: None, state: &state, version: 2, from_version: 1, streams: &streams, bound,
        };
        let bound = Bound {
            level: Some(&level), npc: None, me: &me, id: "a", binding: "main", params: json!({"speed":2}),
            started: true, active: false, enabled: true, scheduled: false, contacts: &contacts, markers: None,
        };
        let shared = vec![("tick", &state["n"]), ("input", &state)];
        let frames = [
            Frame { module: None, shared: shared.clone(), plugins: Map::new(), mode: "step", rows: vec![row(None)], state: None },
            Frame {
                module: Some(Module { name: "m", batch: true, hooks: &hooks, pooled: true }),
                shared, plugins: Map::from_iter([("p".to_owned(), json!({"q":"query"}))]), mode: "step", rows: vec![row(Some(bound)), row(None)], state: None,
            },
        ];
        let mut rules = Rules::new(&crate::cook_rules("return {step(){}}").unwrap()).unwrap();
        for frame in &frames {
            rules.in_script(|c| {
                let written = frame.write(c)?;
                let json = component(c, &frame.json()?, 0)?;
                same(c, written, json, "frame");
                Ok(())
            });
        }
        let bound = &frames[1].json().unwrap()["rows"][0];
        assert_eq!(bound["due"][0], bound["timers"][1]);
        assert_eq!((&bound["me"]["generation"], &bound["results"], &bound["markers"]), (&json!(3), &json!({}), &json!([])));
    }
}
