//! Two-generation progress journal. Both players use this exact conflict and rollback policy.
use super::save_book::{JournalStore, checksum, seal};
use serde_json::{Map, Value, json};

const FORMAT: u64 = world::PROGRESS_FORMAT;
fn serial(value: &Value) -> u64 {
    value["serial"].as_u64().filter(|n| *n <= 9_007_199_254_740_991).unwrap_or(0)
}
/// What counts now. `head` is the highest serial that was ever written.
#[derive(Default)]
struct Found {
    document: Option<Value>,
    /// The document only lives in memory.
    ours: bool,
    head: u64,
    index: Option<u64>,
    /// A later engine wrote it.
    blocked: bool,
    damaged: bool,
}

pub struct Progress<S> {
    game: String,
    build: String,
    store: S,
    memory: Option<Value>,
    /// The document that this run was given last, and the last one that it wrote itself.
    offered: u64,
    own: u64,
    pub status: Value,
}
impl<S: JournalStore> Progress<S> {
    pub fn new(game: &str, build: &str, store: S) -> Self {
        Self { game: game.into(), build: build.into(), store, memory: None, offered: 0, own: 0, status: json!({"mode":"none"}) }
    }
    pub fn offered(&self) -> u64 {
        self.offered
    }
    pub fn reset(&mut self) {
        self.own = 0;
    }
    fn key(&self, name: impl std::fmt::Display) -> String {
        format!("game.{}.progress-v1.{name}", self.game)
    }
    fn generation(&self, index: u64) -> Option<Value> {
        let text = self.store.get(&self.key(index))?;
        let packet: Value = serde_json::from_str(&text).ok()?;
        let fits = packet["format"] == FORMAT
            && packet["game"] == self.game.as_str()
            && packet["index"] == index
            && serial(&packet) > 0
            && packet["sections"].is_object();
        // The browser and Venom write the hash last. Older desktop files are
        // stored with sorted keys, so verify those in their original order too.
        if let Some(hash) = seal(&text) {
            return (fits && packet["hash"] == hash).then_some(packet);
        }
        let mut item = packet.clone();
        let hash = item.as_object_mut()?.remove("hash")?;
        (fits && hash == checksum([&item.to_string(), ""]).as_str()).then_some(packet)
    }
    fn look(&self) -> Found {
        let kept = self.memory.as_ref().map_or(0, serial);
        let mut found = Found { document: self.memory.clone(), ours: true, head: kept, ..Default::default() };
        let Some(raw) = self.store.get(&self.key("head")) else { return found };
        let head: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        if head["format"].as_u64().is_some_and(|f| f > FORMAT) {
            return Found { document: None, blocked: true, ..found };
        }
        let index = u64::from(head["index"] == 1);
        found.index = Some(index);
        let current = self.generation(index).filter(|d| serial(d) == serial(&head) && d["hash"] == head["hash"]);
        let document = current.or_else(|| {
            let most = Some(serial(&head)).filter(|s| *s > 0).unwrap_or(u64::MAX);
            let rest = [index, 1 - index].into_iter().filter_map(|i| self.generation(i));
            rest.filter(|d| serial(d) <= most).max_by_key(serial)
        });
        match &document {
            Some(document) => found.index = document["index"].as_u64(),
            None => found.damaged = true,
        }
        let now = document.as_ref().map_or(0, serial);
        found.head = found.head.max(serial(&head)).max(now);
        if document.is_some() && now >= kept {
            (found.document, found.ours) = (document, false);
        }
        found
    }
    /// The document for the run that starts now, if there is one. `resumed` marks one for a
    /// run that knew an older document.
    pub fn offer(&mut self, resumed: bool) -> Option<Value> {
        let found = self.look();
        self.status = match &found.document {
            Some(d) => json!({"mode":if found.ours {"memory"} else {"persistent"},"serial":serial(d)}),
            None => json!({"mode":"none"}),
        };
        if found.blocked || found.damaged {
            self.status["reason"] = json!(if found.blocked { "newer" } else { "damaged" });
        }
        let document = found.document?;
        self.offered = serial(&document);
        let mut out = json!({"format":FORMAT,"serial":self.offered,"sections":document["sections"]});
        if resumed {
            out["resumed"] = json!(true);
        }
        Some(out)
    }
    /// The run that got the last offer has begun. The one before it may have written since. Only
    /// a page needs this, because its worker answers later. `Keeper::start` waits for nobody.
    pub fn begin(&mut self) -> Option<Value> {
        self.own = 0;
        let now = self.look().document.as_ref().map_or(0, serial);
        if now > self.offered { self.offer(true) } else { None }
    }
    /// Store what a run returned: `{read, sections}`, where `read` is the serial that it knew.
    /// Gives a newer document if there is one, for the run to join. Then nothing is stored.
    pub fn store(&mut self, write: &Value) -> Option<Value> {
        let found = self.look();
        let now = found.document.as_ref().map_or(0, serial);
        if found.blocked {
            self.status = json!({"mode":"none","reason":"newer"});
            return None;
        }
        if !found.ours && now > self.own.max(write["read"].as_u64().unwrap_or(0)) {
            return if now > self.offered { self.offer(true) } else { None };
        }
        // A section that this version does not know stays. One that a later version of the
        // game wrote is not written over.
        let mut next = found.document.as_ref().and_then(|d| d["sections"].as_object().cloned()).unwrap_or_default();
        let (mut newer, mut changed) = (vec![], found.ours);
        for (id, part) in write["sections"].as_object().unwrap_or(&Map::new()) {
            match next.get(id) {
                Some(old) if old["version"].as_u64() > part["version"].as_u64() => newer.push(id.clone()),
                Some(old) if old == part => {}
                _ => {
                    next.insert(id.clone(), part.clone());
                    changed = true;
                }
            }
        }
        let (mode, serial) = if !changed {
            self.own = now;
            ("persistent", now)
        } else {
            let index = u64::from(found.index == Some(0));
            let mut body =
                json!({"format":FORMAT,"game":self.game,"build":self.build,"serial":found.head + 1,"index":index,"sections":next});
            let mut text = body.to_string();
            let hash = checksum([&text, ""]);
            body["hash"] = json!(&hash);
            text.truncate(text.len() - 1);
            text += &format!(",\"hash\":\"{hash}\"}}");
            if text.len() > world::MAX_PROGRESS_BYTES {
                self.status["reason"] = json!("size");
                return None;
            }
            if self.write(&found, index, &body, &text).is_some() {
                self.memory = None;
                self.own = found.head + 1;
                ("persistent", self.own)
            } else {
                // No room, or a folder that nobody may write to. It lasts as long as the game.
                self.memory = Some(body);
                ("memory", found.head + 1)
            }
        };
        self.status = json!({"mode":mode,"serial":serial});
        if !newer.is_empty() {
            self.status["newer"] = json!(newer);
        }
        None
    }
    fn write(&self, found: &Found, index: u64, body: &Value, text: &str) -> Option<()> {
        // The last document of another version, and one that can't be read, stay as they were.
        if found.damaged {
            for i in [0, 1] {
                if let Some(raw) = self.store.get(&self.key(i)) {
                    self.store.set(&self.key(format!("damaged.{i}")), &raw).ok()?;
                }
            }
        } else if let Some(old) = found.document.as_ref().filter(|d| !found.ours && d["build"] != self.build.as_str()) {
            let text = self.store.get(&self.key(old["index"].as_u64()?))?;
            self.store.set(&self.key("before"), &text).ok()?;
        }
        self.store.set(&self.key(index), text).ok()?;
        self.generation(index).filter(|d| d["hash"] == body["hash"])?;
        let head = json!({"format":FORMAT,"serial":body["serial"],"index":index,"hash":body["hash"]});
        self.store.set(&self.key("head"), &head.to_string()).ok()
    }
}
