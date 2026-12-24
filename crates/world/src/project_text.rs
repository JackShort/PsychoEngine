//! Reads the text of a project.
//!
//! The player for the web reads JSON through [`Value`], which keeps it small (see
//! [`parse_json`](crate::parse_json)). The value of a whole world with collision meshes takes
//! many times the room of its text, so entities and assets become values one at a time.
use crate::{Asset, Entity, Project};
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, fmt};

impl Project {
    pub fn from_text(text: &str) -> serde_json::Result<Self> {
        if cfg!(target_arch = "wasm32") { in_parts(text) } else { serde_json::from_str(text) }
    }
}

#[derive(Default)]
struct Parts {
    entities: Vec<Entity>,
    assets: BTreeMap<String, Asset>,
}
fn in_parts(text: &str) -> serde_json::Result<Project> {
    let mut parts = Parts::default();
    let mut from = serde_json::Deserializer::from_str(text);
    let rest = Part::Project(&mut parts).deserialize(&mut from)?;
    from.end()?;
    let mut project: Project = serde_json::from_value(rest)?;
    project.scene.entities = parts.entities;
    project.assets = parts.assets;
    Ok(project)
}
fn item<T: DeserializeOwned, E: Error>(value: Value) -> Result<T, E> {
    serde_json::from_value(value).map_err(E::custom)
}

/// Gives the value of a part without what it moves to `Parts`.
enum Part<'a> {
    Project(&'a mut Parts),
    Scene(&'a mut Parts),
    Entities(&'a mut Vec<Entity>),
    Assets(&'a mut BTreeMap<String, Asset>),
}
impl<'de> DeserializeSeed<'de> for Part<'_> {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Value, D::Error> {
        from.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Part<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Part::Project(_) => "a project",
            Part::Scene(_) => "a scene",
            Part::Entities(_) => "a list of entities",
            Part::Assets(_) => "a map of assets",
        })
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let mut rest = Map::new();
        if let Part::Assets(assets) = &mut self {
            assets.clear();
        }
        while let Some(key) = map.next_key::<String>()? {
            let value = match (&mut self, key.as_str()) {
                (Part::Project(parts), "scene") => map.next_value_seed(Part::Scene(parts))?,
                (Part::Project(parts), "assets") => map.next_value_seed(Part::Assets(&mut parts.assets))?,
                (Part::Scene(parts), "entities") => map.next_value_seed(Part::Entities(&mut parts.entities))?,
                (Part::Assets(assets), _) => {
                    assets.insert(key, item(map.next_value()?)?);
                    continue;
                }
                _ => map.next_value()?,
            };
            rest.insert(key, value);
        }
        Ok(rest.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Value, A::Error> {
        let Part::Entities(entities) = self else {
            return Err(A::Error::invalid_type(serde::de::Unexpected::Seq, &self));
        };
        entities.clear();
        while let Some(value) = list.next_element::<Value>()? {
            entities.push(item(value)?);
        }
        Ok(json!([]))
    }
}
