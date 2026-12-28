//! Save slots shared by the native and browser players. Hosts supply key/value
//! operations. They never choose a generation, classify a file or select a replay.
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::{borrow::Cow, cell::RefCell, collections::HashMap};

/// A failed write never advances the in-memory head. A completed generation is
/// read back through this interface before the pointer moves.
pub trait JournalStore: Clone {
    const LIMIT: usize;
    const BROWSER: bool = false;

    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, text: &str) -> std::io::Result<()>;
    fn keys(&self, prefix: &str) -> Vec<String>;
}

pub const STATE_LIMIT: usize = 64 * 1024 * 1024;
/// The most saves of other versions that a menu is told of.
const OTHERS: usize = 32;
pub fn valid_slot(name: &str) -> bool {
    (1..=96).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
/// The page counts in the 16-bit units of its strings.
pub(super) fn checksum(parts: [&str; 2]) -> String {
    let mix = |h: u32, unit: u32| (h ^ unit).wrapping_mul(16777619);
    let h = parts.iter().fold(2166136261, |h, part| match part.is_ascii() {
        true => part.bytes().fold(h, |h, b| mix(h, b.into())),
        false => part.encode_utf16().fold(h, |h, unit| mix(h, unit.into())),
    });
    format!("{h:08x}")
}
/// The checksum of a written generation. It is the last member, and covers the object without it.
pub(super) fn seal(text: &str) -> Option<&str> {
    let (object, hash) = text.strip_suffix("\"}")?.rsplit_once(",\"hash\":\"")?;
    (checksum([object, "}"]) == hash).then_some(hash)
}
/// What a save must know of its recording. The inputs are passed over without being kept.
#[derive(Deserialize)]
struct Outline<'a> {
    #[serde(borrow)]
    simulation: Cow<'a, str>,
    ticks: u64,
    #[serde(rename = "inputs")]
    _inputs: Vec<IgnoredAny>,
    #[serde(borrow, rename = "integrity")]
    _integrity: Cow<'a, str>,
}
fn parse<S: JournalStore>(raw: Option<String>) -> Option<Value> {
    raw.filter(|r| r.len() < S::LIMIT).and_then(|r| serde_json::from_str(&r).ok())
}
/// One written generation of a slot.
fn mark(simulation: &str, slot: &str, item: &Value) -> String {
    format!("{simulation}.{}.{slot}", item["generation"])
}

pub struct Saves<S> {
    game: String,
    build: String,
    simulation: String,
    prefix: String,
    store: S,
    memory: HashMap<String, Value>,
    /// The pointer of each slot whose newest generation was read whole or just written.
    sound: RefCell<HashMap<String, String>>,
    marked: Vec<String>,
}
impl<S: JournalStore> Saves<S> {
    pub fn new(game: &str, build: &str, simulation: &str, store: S) -> Self {
        Self {
            game: game.into(),
            build: build.into(),
            simulation: simulation.into(),
            prefix: format!("game.{game}.save-v1.{simulation}."),
            store,
            memory: HashMap::new(),
            sound: RefCell::default(),
            marked: vec![],
        }
    }
    pub fn store(&self) -> &S {
        &self.store
    }
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
    pub fn game(&self) -> &str {
        &self.game
    }
    pub fn simulation(&self) -> &str {
        &self.simulation
    }

    pub fn usable(&self, item: &Value) -> bool {
        let Some(record) = item["record"].as_str() else {
            return false;
        };
        if item["schema"] != 1 || item["game"] != self.game.as_str() {
            return false;
        }
        let Some(r) = serde_json::from_str::<Outline>(record).ok().filter(|_| record.len() < S::LIMIT) else {
            return false;
        };
        r.simulation == self.simulation.as_str()
            && item["tick"] == r.ticks
            && (item["interface"].is_null() || item["interface"].is_string())
    }
    pub fn read(&self, index: u64, name: &str) -> Option<Value> {
        if index > 1 {
            return None;
        }
        let text = self.store.get(&format!("{}{index}.{name}", self.prefix))?;
        let packet: Value = serde_json::from_str(&text).ok()?;
        if packet["index"] != index || packet["generation"].as_u64().is_none_or(|v| v > 9_007_199_254_740_991) {
            return None;
        }
        (packet["hash"] == seal(&text)? && self.usable(&packet)).then_some(packet)
    }
    pub fn open(&self, name: &str) -> Option<Value> {
        if !valid_slot(name) {
            return None;
        }
        if let Some(item) = self.memory.get(name) {
            return Some(item.clone());
        }
        let current = self.committed(name);
        if current.is_some() || !S::BROWSER {
            return current;
        }
        // Before version 1 a page wrote a single flat record per slot.
        let mut legacy = parse::<S>(self.store.get(&format!("game.{}.{name}", self.game)))?;
        let record = legacy.get("record")?.as_str()?;
        let ticks = serde_json::from_str::<Outline>(record).ok()?.ticks;
        legacy["schema"] = json!(1);
        legacy["game"] = json!(&self.game);
        legacy["tick"] = json!(ticks);
        legacy["legacy"] = json!(true);
        self.usable(&legacy).then_some(legacy)
    }
    fn committed(&self, name: &str) -> Option<Value> {
        self.sound.borrow_mut().remove(name);
        let pointer = self.store.get(&format!("{}head.{name}", self.prefix))?;
        let head = parse::<S>(Some(pointer.clone()))?;
        let index = head["index"].as_u64().filter(|i| *i <= 1)?;
        if let Some(current) = self.read(index, name) {
            if current["hash"] == head["hash"] && current["generation"] == head["generation"] {
                self.sound.borrow_mut().insert(name.into(), pointer);
                return Some(current);
            }
        }
        let mut prior = self.read(1 - index, name)?;
        (prior["generation"].as_u64()? < head["generation"].as_u64()?).then(|| {
            prior["recovered"] = json!(true);
            prior
        })
    }
    /// `data` carries tick, record, selection, camera, nextId and interface.
    pub fn commit(&mut self, name: &str, data: &Value) -> Result<Value, String> {
        if !valid_slot(name) {
            return Err("Invalid save slot name".into());
        }
        let pointer = format!("{}head.{name}", self.prefix);
        let head = self.store.get(&pointer);
        // It takes a read of the whole slot to tell a sound generation from a damaged one.
        let sound = !S::BROWSER && head.is_some() && !self.memory.contains_key(name) && self.sound.borrow().get(name) == head.as_ref();
        let head = parse::<S>(head).unwrap_or(Value::Null);
        let previous = if sound { Some(head.clone()) } else { self.open(name) };
        let tick = data["tick"].clone();
        let mut item = json!({"schema":1,"game":self.game,"build":self.build,"tick":tick,"record":data["record"],
            "selection":data["selection"],"camera":data["camera"],"nextId":data["nextId"],"interface":data["interface"]});
        if S::BROWSER {
            let map = item.as_object_mut().unwrap();
            map.remove("selection");
            for key in ["camera", "nextId", "interface"] {
                if data.get(key).is_none() {
                    map.remove(key);
                }
            }
        }
        if !self.usable(&item) {
            return Err("This recording does not match the game".into());
        }
        let written = (|| -> Option<(u64, u64)> {
            let active = match &previous {
                Some(p) if p["recovered"] == true => p["index"].as_u64(),
                _ => head["index"].as_u64(),
            };
            let index = if active == Some(0) { 1 } else { 0 };
            let generation = previous
                .as_ref()
                .and_then(|p| p["generation"].as_u64())
                .unwrap_or(0)
                .max(head["generation"].as_u64().filter(|n| *n <= 9_007_199_254_740_991).unwrap_or(0))
                + 1;
            if generation > 9_007_199_254_740_991 {
                return None;
            }
            item["index"] = json!(index);
            item["generation"] = json!(generation);
            let mut text = item.to_string();
            let hash = checksum([&text, ""]);
            text.truncate(text.len() - 1);
            text += &format!(",\"hash\":\"{hash}\"}}");
            if text.len() >= S::LIMIT {
                return None;
            }
            let slot = format!("{}{index}.{name}", self.prefix);
            self.store.set(&slot, &text).ok()?;
            if self.store.get(&slot)? != text {
                return None;
            }
            let head = json!({"index":index,"generation":generation,"hash":hash}).to_string();
            self.store.set(&pointer, &head).ok()?;
            self.sound.borrow_mut().insert(name.into(), head);
            Some((generation, index))
        })();
        Ok(match written {
            Some((generation, index)) => {
                self.memory.remove(name);
                json!({"mode":"persistent","slot":name,"tick":tick,"generation":generation,"index":index})
            }
            None => {
                // Keep the last committed generation readable after a full
                // disk or an interruption, with the new value held in memory.
                for key in ["index", "generation"] {
                    item.as_object_mut().and_then(|item| item.remove(key));
                }
                self.memory.insert(name.into(), item);
                let reason = if S::BROWSER { "Save available in this tab only" } else { "Save available in this session only" };
                json!({"mode":"memory","slot":name,"tick":tick,"reason":reason})
            }
        })
    }
    /// Saves of this game that `open` does not give: `version` if another version of the game
    /// wrote them, `damaged` if neither generation can be read. `refused` says that this build
    /// tried one and it did not fit. They stay where they are, so the version that wrote one
    /// still opens it. Reads every one of them whole.
    pub fn others(&self) -> Vec<Value> {
        let mut found: Vec<Value> = self
            .written()
            .into_iter()
            .filter_map(|(simulation, slot)| {
                let Some(item) = self.writer(&simulation).open(&slot) else {
                    return Some(json!({"slot":slot,"reason":"damaged"}));
                };
                let refused = self.refused(&simulation, &slot, &item);
                (refused || simulation != self.simulation)
                    .then(|| json!({"slot":slot,"reason":"version","tick":item["tick"],"build":item["build"],"refused":refused}))
            })
            .collect();
        found.sort_by_key(|v| (std::cmp::Reverse(v["tick"].as_u64()), v["slot"].to_string(), v["build"].to_string()));
        found.truncate(OTHERS);
        found
    }
    /// What `load` tries for a slot: the save of this version, or else the longest one that
    /// another version wrote there. `from` names the identity that wrote it. Only a replay
    /// shows whether it fits. One that did not is left out from then on.
    pub fn openable(&self, name: &str) -> Option<Value> {
        let own = self.open(name).filter(|item| !self.refused(&self.simulation, name, item));
        own.or_else(|| {
            let found = self.written().into_iter().filter(|(simulation, slot)| slot == name && *simulation != self.simulation);
            let mut items: Vec<Value> = found
                .filter_map(|(simulation, slot)| {
                    let mut item = self.writer(&simulation).open(&slot)?;
                    item["from"] = json!(simulation);
                    (!self.refused(&simulation, &slot, &item)).then_some(item)
                })
                .collect();
            items.sort_by_key(|item| (item["tick"].as_u64(), item["from"].to_string()));
            items.pop()
        })
    }
    /// Remember that this build can't go on from a save, so it is not offered again.
    pub fn refuse(&mut self, name: &str, item: &Value) {
        let mark = mark(item["from"].as_str().unwrap_or(&self.simulation), name, item);
        let mut marks = self.marks();
        if !marks.contains(&mark) {
            marks.push(mark);
        }
        let extra = marks.len().saturating_sub(2 * OTHERS);
        marks.drain(..extra);
        let _ = self.store.set(&self.refused_key(), &json!({"build":self.build,"saves":marks}).to_string());
        self.marked = marks;
    }
    pub fn refused(&self, simulation: &str, name: &str, item: &Value) -> bool {
        self.marks().contains(&mark(simulation, name, item))
    }
    /// Another build may have another engine, so what it refused counts for nothing here.
    pub fn marks(&self) -> Vec<String> {
        let kept = parse::<S>(self.store.get(&self.refused_key())).filter(|kept| kept["build"] == self.build.as_str());
        kept.and_then(|kept| serde_json::from_value(kept["saves"].clone()).ok()).unwrap_or_else(|| self.marked.clone())
    }
    fn refused_key(&self) -> String {
        format!("game.{}.save-refused-v1", self.game)
    }
    fn writer(&self, simulation: &str) -> Self {
        Self::new(&self.game, &self.build, simulation, self.store.clone())
    }
    /// The identity and the slot of every save of this game, of whatever version.
    pub fn written(&self) -> Vec<(String, String)> {
        let family = format!("game.{}.save-v1.", self.game);
        let keys = self.store.keys(&family);
        let parts = keys.iter().filter_map(|key| key.strip_prefix(&family)?.split_once('.'));
        parts
            .filter_map(|(simulation, rest)| Some((simulation.to_string(), rest.strip_prefix("head.")?.to_string())))
            .filter(|(_, slot)| valid_slot(slot))
            .collect()
    }
    pub fn recording(&self, name: &str) -> Result<String, String> {
        self.open(name).and_then(|item| item["record"].as_str().map(String::from)).ok_or_else(|| "No recording in this slot".into())
    }
    /// A shared recording contains only deterministic inputs. UI state,
    /// display settings, camera and local storage never cross this boundary.
    pub fn import_recording(&self, text: &str) -> Result<Value, String> {
        let ticks = serde_json::from_str::<Outline>(text).ok().map(|r| r.ticks);
        let item = json!({"schema":1,"game":self.game,"tick":ticks,"record":text});
        if self.usable(&item) { Ok(item) } else { Err("Choose a compatible recording from this game.".into()) }
    }
}

/// The local slot describes persistence in the UI. An error on any slot is
/// visible until another write succeeds.
pub fn tell_save(previous: &mut Value, slot: &str, status: Result<&Value, &str>) {
    if let (Ok(current), "local") = (status, slot) {
        *previous = current.clone();
    }
    let Some(fields) = previous.as_object_mut() else { return };
    let reason = match status {
        Ok(current) if current["mode"] == "persistent" => None,
        Ok(current) => current.get("reason").and_then(Value::as_str),
        Err(reason) => Some(reason),
    };
    if let Some(reason) = reason {
        fields.insert("error".into(), reason.into());
    } else {
        fields.shift_remove("error");
    }
}
