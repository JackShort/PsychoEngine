//! The interface owns interaction, while view() remains the sole owner of
//! values and rendering. No browser form element participates in layout.
use super::{Result, Value, json, tree::Node};
use glam::Vec2;

struct Scale {
    min: f64,
    max: f64,
    step: f64,
    value: f64,
    vertical: bool,
}
impl Scale {
    fn read(props: &Value) -> Result<Self> {
        let number = |id: &str, default: f64| -> Result<f64> {
            match props.get(id) {
                None => Ok(default),
                Some(v) => v
                    .as_f64()
                    .filter(|n| n.is_finite() && n.abs() <= 1e12)
                    .ok_or_else(|| format!("slider {id} requires a finite number")),
            }
        };
        let min = number("min", 0.)?;
        let max = number("max", 100.)?;
        let step = number("step", 1.)?;
        let value = number("value", min)?;
        let vertical = match props.get("orientation").and_then(Value::as_str) {
            Some("vertical") => true,
            Some("horizontal") | None => false,
            _ => return Err("slider orientation must be horizontal or vertical".into()),
        };
        if step <= 0. || max <= min || !(min..=max).contains(&value) || (max - min) / step > 1e9 {
            return Err("slider requires min < max, an in-range value and a positive step".into());
        }
        Ok(Self {
            min,
            max,
            step,
            value,
            vertical,
        })
    }
    fn change(&self, request: f64) -> Value {
        let value = if request >= self.max {
            self.max
        } else {
            (self.min + ((request - self.min) / self.step).round() * self.step)
                .clamp(self.min, self.max)
        };
        json!({"value":value,"previous":self.value,"fraction":(value-self.min)/(self.max-self.min)})
    }
}
pub(super) fn check(role: &str, props: &Value) -> Result<()> {
    if props.get("onChange").is_none() {
        return Ok(());
    }
    if role == "slider" {
        Scale::read(props)?;
    }
    if matches!(role, "checkbox" | "switch" | "radio")
        && props.get("checked").is_some_and(|v| !v.is_boolean())
    {
        return Err("checked must be a boolean".into());
    }
    Ok(())
}
impl Node {
    fn scale_control(&self) -> Option<Scale> {
        if self.role == "slider" && self.props.get("onChange").is_some() {
            Scale::read(&self.props).ok()
        } else {
            None
        }
    }
    pub(super) fn range_key(&self, key: &str) -> Option<Value> {
        let r = self.scale_control()?;
        let plus = if self.paint.text.rtl { -r.step } else { r.step };
        let to = match key {
            "Home" => r.min,
            "End" => r.max,
            "PageDown" => r.value - 10. * r.step,
            "PageUp" => r.value + 10. * r.step,
            "ArrowLeft" | "DPadLeft" => r.value - plus,
            "ArrowRight" | "DPadRight" => r.value + plus,
            "ArrowDown" => r.value - r.step,
            "ArrowUp" => r.value + r.step,
            "DPadDown" if r.vertical => r.value - r.step,
            "DPadUp" if r.vertical => r.value + r.step,
            _ => return None,
        };
        Some(r.change(to))
    }
    pub(super) fn range_set(&self, value: f64) -> Option<Value> {
        let r = self.scale_control()?;
        Some(r.change(value))
    }
    pub(super) fn range_at(&self, p: Vec2) -> Option<Value> {
        let point = if let Some(panel) = &self.panel {
            panel.unproject(p)?
        } else {
            p
        };
        self.range_at_local(point)
    }
    pub(super) fn range_at_local(&self, point: Vec2) -> Option<Value> {
        let r = self.scale_control()?;
        let local = self.matrix.inverse().transform_point2(point) - self.local.lo();
        let mut position = if r.vertical {
            1. - local.y / self.local.height
        } else {
            local.x / self.local.width
        };
        if !r.vertical && self.paint.text.rtl {
            position = 1. - position
        }
        if !position.is_finite() {
            return None;
        }
        Some(r.change(r.min + f64::from(position.clamp(0., 1.)) * (r.max - r.min)))
    }
    pub(super) fn toggled(&self) -> Option<Value> {
        if self.props.get("onChange").is_none()
            || !matches!(self.role.as_str(), "switch" | "radio" | "checkbox")
        {
            return None;
        }
        let old = self.flag("checked");
        let value = self.role == "radio" || !old;
        Some(json!({"checked":value,"value":value,"previous":old}))
    }
    pub(super) fn range_semantics(&self, row: &mut Value) {
        let Some(r) = self.scale_control() else {
            return;
        };
        row["min"] = json!(r.min);
        row["max"] = json!(r.max);
        row["value"] = json!(r.value);
        row["step"] = json!(r.step);
        row["orientation"] = json!(if r.vertical { "vertical" } else { "horizontal" });
    }
}
