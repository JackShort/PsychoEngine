//! Compiler-side record exchange uses the same validation, default values,
//! field ordering and word encodings as simulation-v2. Native authoring
//! guests have no scene handles. Entity fields cannot cross that boundary.
use super::{Field, Kind, Map, Method, Mode, Result, Value, schema, wire};

pub struct Record(schema::Layout);

pub fn token(name: &str) -> u32 {
    wire::key(name)
}

pub fn check_methods(methods: &Map<String, Method>) -> Result<()> {
    schema::symbols(methods.keys(), "method")?;
    for (name, method) in methods {
        if method.mode != Mode::Query {
            return Err(format!("{name} must be a pure query"));
        }
        Record::new(&method.params).map_err(|e| format!("{name}.params.{e}"))?;
        Record::new(&method.results).map_err(|e| format!("{name}.results.{e}"))?;
    }
    Ok(())
}

impl Record {
    pub fn new(fields: &Map<String, Field>) -> Result<Self> {
        if fields.values().any(|f| f.kind == Kind::Entity) {
            return Err("native records cannot hold entity handles".into());
        }
        schema::Layout::new(fields).map(Self)
    }
    pub fn words(&self) -> usize {
        self.0.words
    }
    pub fn pack(&self, value: &Value) -> Result<Vec<u32>> {
        let object = value.as_object().ok_or("expected a field map")?;
        if let Some(name) = object.keys().find(|k| !self.0.fields.contains_key(*k)) {
            return Err(format!("unknown field {name}"));
        }
        let mut words = Vec::with_capacity(self.words());
        for (name, field) in &self.0.fields {
            let v = object
                .get(name)
                .or(field.default.as_ref())
                .ok_or_else(|| format!("missing field {name}"))?;
            words.extend(
                field
                    .encode(v, None)
                    .map_err(|err| format!("{name}: {err}"))?,
            );
        }
        Ok(words)
    }
    pub fn unpack(&self, words: &[u32]) -> Result<Value> {
        if words.len() != self.words() {
            return Err(format!("record requires {} words", self.words()));
        }
        let mut offset = 0;
        let mut values = serde_json::Map::new();
        let handles = schema::Symbols::new();
        for (name, field) in &self.0.fields {
            let end = offset + field.words();
            let v = field
                .decode(&words[offset..end], &handles)
                .map_err(|err| format!("{name}: {err}"))?;
            values.insert(name.clone(), v);
            offset = end;
        }
        Ok(Value::Object(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ordered_records_round_trip_exact_word_shapes() {
        let fields = serde_json::from_value(json!({
            "signed":{"type":"i32"}, "rotation":{"type":"quat"},
            "flags":{"type":"bool","count":2,"default":[true,false]},
            "gains":{"type":"vec2","count":2,"min":-2,"max":2}
        }))
        .unwrap();
        let r = Record::new(&fields).unwrap();
        let mut sample = json!({"rotation":[0,0,0,1],"gains":[[-1,0],[1,2]],"signed":-9});
        let words = r.pack(&sample).unwrap();
        assert_eq!(words.len(), 11);
        assert_eq!(&words[..4], &[1, 0, (-1f32).to_bits(), 0]);
        assert_eq!(words[10], (-9i32) as u32);
        assert_eq!(r.pack(&r.unpack(&words).unwrap()).unwrap(), words);
        sample["gains"][0][0] = json!(2.1);
        assert!(r.pack(&sample).is_err());
        let mut invalid = words.clone();
        invalid[2] = f32::NAN.to_bits();
        assert!(r.unpack(&invalid).is_err());
        invalid[0] = 2;
        assert!(r.unpack(&invalid).is_err());
        assert!(r.unpack(&words[..10]).is_err());
        assert!(r.pack(&json!({})).is_err());
        let handles = serde_json::from_value(json!({"handle":{"type":"entity"}})).unwrap();
        assert!(Record::new(&handles).is_err());
    }
}
