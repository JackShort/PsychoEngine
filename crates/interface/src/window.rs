//! Bounded keyed virtual windows. Only overscanned rows have layout nodes.
//! Route reveals back through the scroll owner instead of mounting a substitute.
use super::*;

pub(crate) fn validate(windows: &Value) -> Result<()> {
    let lists = windows
        .as_object()
        .ok_or("expected virtual window records")?;
    for (id, w) in lists {
        let Some(keys) = w["keys"].as_array() else {
            continue;
        };
        let mut seen = Set::new();
        for key in keys {
            let key = key.as_str().ok_or("expected a virtual item key")?;
            if key.is_empty()
                || key.len() > tree::MAX_ID_LEN
                || key.chars().any(char::is_control)
                || !seen.insert(key)
            {
                return Err(format!(
                    "window {id} has an invalid or duplicate key {key:?}"
                ));
            }
        }
    }
    Ok(())
}

impl Surface {
    pub(crate) fn window_report(&self) -> Value {
        let mut out = json!({});
        if let Some(lists) = self.windows.as_object() {
            for (id, w) in lists {
                let mut record = json!({});
                if let Some(row) = w.as_object() {
                    for (key, value) in row {
                        if key != "keys" {
                            record[key] = value.clone()
                        }
                    }
                }
                let keys = w["keys"].as_array().map_or(0, Vec::len);
                record["keyed"] = json!(keys > 0);
                let entries=self.tree.nodes.iter().filter(|n|n.attr("virtualList")==Some(id.as_str())).map(|n|
                    json!({"key":n.props["virtualKey"],"index":n.props["virtualIndex"],"node":n.id,"visible":n.visible,"selected":n.flag("selected")})
                ).collect::<Vec<_>>();
                record["items"] = json!(entries);
                out[id] = record;
            }
        }
        out
    }

    pub fn item(&self, query: &Value) -> Result<Value> {
        let list = query["list"]
            .as_str()
            .ok_or("item.list requires the scroll owner ID")?;
        let owner = self
            .tree
            .get(list)
            .ok_or_else(|| format!("missing list {list}"))?;
        let window = self
            .windows
            .get(list)
            .ok_or_else(|| format!("{list} is not a virtual window"))?;
        let key = query["key"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| query["key"].as_i64().map(|n| n.to_string()))
            .ok_or("item.key must be a string or integer")?;
        let total = window["total"].as_u64().ok_or("missing item count")? as usize;
        let items = window["keys"].as_array();
        let index = match items {
            Some(keys) if !keys.is_empty() => keys.iter().position(|v| v.as_str() == Some(&key)),
            _ => key
                .parse::<usize>()
                .ok()
                .filter(|i| *i < total && i.to_string() == key)
                .or_else(|| {
                    self.tree.nodes.iter().find_map(|n| {
                        (n.attr("virtualList") == Some(list)
                            && n.attr("virtualKey") == Some(key.as_str()))
                        .then(|| n.props["virtualIndex"].as_u64().map(|i| i as usize))
                        .flatten()
                    })
                }),
        };
        let Some(index) = index else {
            return Ok(json!({"list":list,"key":key,"found":false,"total":total}));
        };
        let height = window["rowHeight"]
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.)
            .ok_or("invalid row height")?;
        let row = self
            .tree
            .nodes
            .iter()
            .find(|n| n.attr("virtualList") == Some(list) && n.props["virtualIndex"] == index);
        let top = height * index as f64;
        let start = f64::from(owner.scroll);
        let content_height = f64::from(owner.content.height);
        let end = start + content_height;
        let target = if top < start || height > content_height {
            top
        } else if top + height > end {
            top + height - content_height
        } else {
            start
        };
        let target = target.clamp(0., f64::from(owner.scroll_limit));
        let clip = owner.bounds.intersect(owner.clip);
        let scale = f64::from(self.tree.viewport.scale);
        let available =
            owner.visible && owner.paint.scrollable && !owner.disabled && self.tree.in_scope(owner);
        Ok(
            json!({"list":list,"key":key,"found":true,"index":index,"total":total,
            "node":row.map(|n|&n.id),"mounted":row.is_some(),"visible":row.is_some_and(|n|n.visible),
            "selected":row.map(|n|n.flag("selected")),"available":available,
            "scroll":start,"target":target,"delta":(target-start)*scale,
            "point":(clip.center()*self.tree.viewport.scale).to_array(),"units":"CSS pixels for point and delta, logical pixels for offsets"}),
        )
    }
    fn scroll_to(&mut self, list: &str, key: &Value, event: &Value) -> Result<bool> {
        let item = self.item(&json!({"list":list,"key":key}))?;
        if item["found"] != true || item["available"] != true {
            return Err(format!("item {key} in {list} is unavailable for reveal"));
        }
        let scroll =
            json!({"type":"scroll","node":list,"delta":item["delta"],"source":event["source"]});
        self.router
            .route(&self.tree, &scroll, &self.package.config.hot_keys)
    }
    pub(crate) fn reveal(&mut self, event: &Value) -> Result<bool> {
        let list = event["node"]
            .as_str()
            .ok_or("reveal requires its scroll owner node")?;
        self.scroll_to(list, &event["key"], event)
    }

    // If the next bound item lies just outside the mounted viewport, a
    // regular Tab or D-pad step scrolls it into view before focusing it.
    pub(crate) fn traverse_window(&mut self, e: &Value) -> Result<bool> {
        let Some(n) = self.tree.get(&self.router.input.focus) else {
            return Ok(false);
        };
        let Some(list) = n.attr("virtualList").map(str::to_owned) else {
            return Ok(false);
        };
        if let Some(key) = e["key"].as_str() {
            if n.range_key(key).is_some() {
                return Ok(false);
            }
            if key.starts_with("Arrow")
                && (n.editable()
                    || self.package.config.hot_keys.contains_key(key)
                    || self
                        .tree
                        .ancestors(&n.id)
                        .iter()
                        .any(|&i| self.tree.nodes[i].props.get("onKey").is_some()))
            {
                return Ok(false);
            }
        }
        let backward = match (e["type"].as_str(), e["key"].as_str()) {
            (Some("tab"), _) => e["reverse"] == true,
            (_, Some("Tab" | "Next" | "DPadDown" | "DPadRight")) => e["shift"] == true,
            (_, Some("Previous" | "DPadUp" | "DPadLeft")) => true,
            (_, Some("ArrowDown")) => false,
            (_, Some("ArrowUp")) => true,
            (_, Some("ArrowLeft")) => !self.view.rtl(),
            (_, Some("ArrowRight")) => self.view.rtl(),
            _ => return Ok(false),
        };
        let Some(i) = n.props["virtualIndex"].as_u64() else {
            return Ok(false);
        };
        let index = if backward {
            i.checked_sub(1)
        } else {
            i.checked_add(1)
        };
        let Some(index) = index.filter(|&j| j < n.props["virtualCount"].as_u64().unwrap_or(0))
        else {
            return Ok(false);
        };
        let key = self.windows[&list]["keys"]
            .get(index as usize)
            .cloned()
            .unwrap_or_else(|| json!(index));
        let item = self.item(&json!({"list":list,"key":key}))?;
        if item["available"] != true || item["delta"].as_f64().is_none_or(|d| d.abs() < 0.01) {
            return Ok(false);
        }
        self.scroll_to(&list, &key, e)?;
        self.update(
            &self.model.clone(),
            self.requested_view.clone(),
            self.last_ms,
            self.last_matrix,
        )?;
        self.needs_view = true;
        let node = self.tree.nodes.iter().find(|n| {
            n.attr("virtualList") == Some(&list)
                && n.props["virtualIndex"] == index
                && n.visible
                && n.focusable
                && !n.disabled
                && self.tree.in_scope(n)
        });
        let Some(node) = node else { return Ok(false) };
        let focus = json!({"type":"focus","node":node.id,"source":e["source"]});
        self.router
            .route(&self.tree, &focus, &self.package.config.hot_keys)
    }
}
