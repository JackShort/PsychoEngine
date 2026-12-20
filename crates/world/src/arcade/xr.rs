//! Deterministic fixed-step WebXR 6DoF controller and hand-tracking input.
//!
//! All poses and analog channels are quantized to fixed-point integers before
//! entering the committed simulation state so recordings, seeks, restores, and
//! replays are bit-for-bit identical across native and WebAssembly builds.
use super::*;

pub const MAX_XR_BYTES: usize = 8192;
const POS_SCALE: f64 = 10_000.0;
const QUAT_SCALE: f64 = 10_000.0;
const UNIT_SCALE: f64 = 1_000.0;
const MAX_POS_METERS: f64 = 1_000.0;
const MAX_YAW_RAD: f64 = 100.0;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ReferenceSpace {
    #[default]
    Local,
    LocalFloor,
}

impl ReferenceSpace {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::LocalFloor => "local-floor",
        }
    }
}

/// Fixed-point 6DoF rigid pose in the active XR reference space.
/// Position is stored in 0.1 mm units; orientation is a normalized quaternion
/// stored in 1/10000 units.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct XrPose {
    pub position: [i32; 3],
    pub orientation: [i16; 4],
}

impl Default for XrPose {
    fn default() -> Self {
        Self {
            position: [0, 0, 0],
            orientation: [0, 0, 0, QUAT_SCALE as i16],
        }
    }
}

impl XrPose {
    pub fn position_f64(&self) -> [f64; 3] {
        self.position.map(|v| v as f64 / POS_SCALE)
    }
    pub fn orientation_f64(&self) -> [f64; 4] {
        self.orientation.map(|v| v as f64 / QUAT_SCALE)
    }
    /// Forward (-Z) unit direction in the reference space, quantized consistently.
    pub fn forward_f64(&self) -> [f64; 3] {
        let [x, y, z, w] = self.orientation_f64();
        let fx = -2.0 * (x * z + w * y);
        let fy = -2.0 * (y * z - w * x);
        let fz = -(1.0 - 2.0 * (x * x + y * y));
        let len = (fx * fx + fy * fy + fz * fz).sqrt();
        if len <= 1e-9 {
            return [0.0, 0.0, -1.0];
        }
        let q = |v: f64| ((v / len) * QUAT_SCALE).round() / QUAT_SCALE;
        [q(fx), q(fy), q(fz)]
    }
    fn to_json(&self, with_direction: Option<&str>) -> Value {
        let mut obj = json!({
            "position": self.position_f64(),
            "orientation": self.orientation_f64(),
        });
        if let Some(key) = with_direction {
            obj[key] = json!(self.forward_f64());
        }
        obj
    }
}

/// Articulated WebXR hand joints and deterministic pinch reading.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct XrHand {
    pub wrist: XrPose,
    pub thumb_tip: XrPose,
    pub index_tip: XrPose,
    /// Pinch strength in 0..=1000 (0.0 ..= 1.0).
    pub pinch: u16,
    pub pinching: bool,
}

impl XrHand {
    pub fn pinch_f64(&self) -> f64 {
        self.pinch as f64 / UNIT_SCALE
    }
    fn to_json(&self) -> Value {
        json!({
            "wrist": self.wrist.to_json(None),
            "thumbTip": self.thumb_tip.to_json(None),
            "indexTip": self.index_tip.to_json(None),
            "pinch": self.pinch_f64(),
            "pinching": self.pinching,
        })
    }
}

/// One tracked left or right WebXR controller / hand input source.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct XrController {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<XrPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grip: Option<XrPose>,
    /// Primary trigger analog value in 0..=1000.
    #[serde(default)]
    pub trigger: u16,
    /// Grip/squeeze analog value in 0..=1000.
    #[serde(default)]
    pub squeeze: u16,
    /// Thumbstick X/Y in -1000..=1000.
    #[serde(default)]
    pub thumbstick: [i16; 2],
    /// Bitmask: bit0=trigger, bit1=squeeze, bit2=touchpad, bit3=thumbstick,
    /// bit4=primary(A/X), bit5=secondary(B/Y), bit6=select, bit7=squeezeEvent.
    #[serde(default)]
    pub buttons: u32,
    #[serde(default)]
    pub select: bool,
    #[serde(default)]
    pub squeeze_pressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand: Option<XrHand>,
}

impl XrController {
    pub fn trigger_f64(&self) -> f64 {
        self.trigger as f64 / UNIT_SCALE
    }
    pub fn squeeze_f64(&self) -> f64 {
        self.squeeze as f64 / UNIT_SCALE
    }
    pub fn thumbstick_f64(&self) -> [f64; 2] {
        self.thumbstick.map(|v| v as f64 / UNIT_SCALE)
    }
    pub fn primary_down(&self) -> bool {
        (self.buttons & (1 << 4)) != 0
    }
    pub fn secondary_down(&self) -> bool {
        (self.buttons & (1 << 5)) != 0
    }
    pub fn select_active(&self) -> bool {
        self.select || (self.buttons & 1) != 0 || self.trigger >= 500 || self.pinching()
    }
    pub fn squeeze_active(&self) -> bool {
        self.squeeze_pressed || (self.buttons & (1 << 1)) != 0 || self.squeeze >= 500
    }
    pub fn pinching(&self) -> bool {
        self.hand.is_some_and(|h| h.pinching)
    }
    pub fn pinch_u16(&self) -> u16 {
        self.hand.map_or(0, |h| h.pinch)
    }
    fn to_json(&self, previous: Option<&Self>) -> Value {
        let edge = |now: bool, prev: bool| (now && !prev, !now && prev);
        let (sel_p, sel_r) = edge(self.select_active(), previous.is_some_and(Self::select_active));
        let (sq_p, sq_r) = edge(
            self.squeeze_active(),
            previous.is_some_and(Self::squeeze_active),
        );
        let (pin_p, pin_r) = edge(self.pinching(), previous.is_some_and(Self::pinching));
        let (pri_p, pri_r) = edge(self.primary_down(), previous.is_some_and(Self::primary_down));
        let (sec_p, sec_r) = edge(
            self.secondary_down(),
            previous.is_some_and(Self::secondary_down),
        );
        let mut obj = json!({
            "trigger": self.trigger_f64(),
            "squeeze": self.squeeze_f64(),
            "thumbstick": self.thumbstick_f64(),
            "buttons": self.buttons,
            "select": self.select_active(),
            "squeezePressed": self.squeeze_active(),
            "pressed": {
                "select": sel_p,
                "squeeze": sq_p,
                "pinch": pin_p,
                "primary": pri_p,
                "secondary": sec_p,
            },
            "released": {
                "select": sel_r,
                "squeeze": sq_r,
                "pinch": pin_r,
                "primary": pri_r,
                "secondary": sec_r,
            }
        });
        if let Some(aim) = &self.aim {
            obj["aim"] = aim.to_json(Some("direction"));
        }
        if let Some(grip) = &self.grip {
            obj["grip"] = grip.to_json(None);
        }
        if let Some(hand) = &self.hand {
            obj["hand"] = hand.to_json();
        }
        obj
    }
}

/// Complete committed XR input state for one simulation tick.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct XrState {
    #[serde(default)]
    pub space: ReferenceSpace,
    /// Comfort snap-turn / recenter yaw offset in 0.0001 radian units.
    #[serde(default)]
    pub yaw_offset: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<XrPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<XrController>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<XrController>,
}

impl XrState {
    pub fn yaw_offset_f64(&self) -> f64 {
        self.yaw_offset as f64 / POS_SCALE
    }
    pub fn frame_json(&self, previous: Option<&Self>) -> Value {
        let mut obj = json!({
            "active": true,
            "space": self.space.as_str(),
            "yawOffset": self.yaw_offset_f64(),
        });
        if let Some(head) = &self.head {
            obj["head"] = head.to_json(Some("forward"));
        }
        if let Some(left) = &self.left {
            obj["left"] = left.to_json(previous.and_then(|p| p.left.as_ref()));
        }
        if let Some(right) = &self.right {
            obj["right"] = right.to_json(previous.and_then(|p| p.right.as_ref()));
        }
        obj
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawPose {
    position: [f64; 3],
    orientation: [f64; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawHand {
    wrist: RawPose,
    thumb_tip: RawPose,
    index_tip: RawPose,
    #[serde(default)]
    pinch: f64,
    #[serde(default)]
    pinching: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawController {
    #[serde(default)]
    aim: Option<RawPose>,
    #[serde(default)]
    grip: Option<RawPose>,
    #[serde(default)]
    trigger: f64,
    #[serde(default)]
    squeeze: f64,
    #[serde(default)]
    thumbstick: [f64; 2],
    #[serde(default)]
    buttons: u32,
    #[serde(default)]
    select: bool,
    #[serde(default)]
    squeeze_pressed: bool,
    #[serde(default)]
    hand: Option<RawHand>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawXr {
    #[serde(default)]
    space: ReferenceSpace,
    #[serde(default)]
    yaw_offset: f64,
    #[serde(default)]
    head: Option<RawPose>,
    #[serde(default)]
    left: Option<RawController>,
    #[serde(default)]
    right: Option<RawController>,
}

fn quantize_pose(raw: RawPose, label: &str) -> Result<XrPose> {
    let mut pos = [0i32; 3];
    for (i, v) in raw.position.into_iter().enumerate() {
        if !v.is_finite() || v.abs() > MAX_POS_METERS {
            return Err(format!("xr.{label}.position must be finite within ±{MAX_POS_METERS} m"));
        }
        pos[i] = (v * POS_SCALE).round() as i32;
    }
    if raw.orientation.iter().any(|v| !v.is_finite()) {
        return Err(format!("xr.{label}.orientation must be finite"));
    }
    let len_sq: f64 = raw.orientation.iter().map(|v| v * v).sum();
    if (len_sq - 1.0).abs() > 0.05 {
        return Err(format!("xr.{label}.orientation must be a unit quaternion"));
    }
    let len = len_sq.sqrt();
    let mut ori = [0i16; 4];
    for (i, v) in raw.orientation.into_iter().enumerate() {
        let n = (v / len).clamp(-1.0, 1.0);
        ori[i] = (n * QUAT_SCALE).round() as i16;
    }
    Ok(XrPose {
        position: pos,
        orientation: ori,
    })
}

fn quantize_unit(v: f64, label: &str) -> Result<u16> {
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(format!("xr.{label} must be in 0..1"));
    }
    Ok((v * UNIT_SCALE).round() as u16)
}

fn quantize_signed(v: f64, label: &str) -> Result<i16> {
    if !v.is_finite() || !(-1.0..=1.0).contains(&v) {
        return Err(format!("xr.{label} must be in -1..1"));
    }
    Ok((v * UNIT_SCALE).round() as i16)
}

fn quantize_hand(raw: RawHand, side: &str) -> Result<XrHand> {
    Ok(XrHand {
        wrist: quantize_pose(raw.wrist, &format!("{side}.hand.wrist"))?,
        thumb_tip: quantize_pose(raw.thumb_tip, &format!("{side}.hand.thumbTip"))?,
        index_tip: quantize_pose(raw.index_tip, &format!("{side}.hand.indexTip"))?,
        pinch: quantize_unit(raw.pinch, &format!("{side}.hand.pinch"))?,
        pinching: raw.pinching,
    })
}

fn quantize_controller(raw: RawController, side: &str) -> Result<XrController> {
    let aim = raw
        .aim
        .map(|p| quantize_pose(p, &format!("{side}.aim")))
        .transpose()?;
    let grip = raw
        .grip
        .map(|p| quantize_pose(p, &format!("{side}.grip")))
        .transpose()?;
    let hand = raw
        .hand
        .map(|h| quantize_hand(h, side))
        .transpose()?;
    Ok(XrController {
        aim,
        grip,
        trigger: quantize_unit(raw.trigger, &format!("{side}.trigger"))?,
        squeeze: quantize_unit(raw.squeeze, &format!("{side}.squeeze"))?,
        thumbstick: [
            quantize_signed(raw.thumbstick[0], &format!("{side}.thumbstick[0]"))?,
            quantize_signed(raw.thumbstick[1], &format!("{side}.thumbstick[1]"))?,
        ],
        buttons: raw.buttons,
        select: raw.select,
        squeeze_pressed: raw.squeeze_pressed,
        hand,
    })
}

/// Validate and quantize an `xr` input field. `null` clears active XR input.
pub fn parse_opt(value: &Value) -> Result<Option<XrState>> {
    if value.is_null() {
        return Ok(None);
    }
    if !value.is_object() || value.to_string().len() > MAX_XR_BYTES {
        return Err(format!("xr input must be an object up to {MAX_XR_BYTES} bytes"));
    }
    let raw: RawXr = serde_json::from_value(value.clone()).map_err(|e| format!("xr: {e}"))?;
    if !raw.yaw_offset.is_finite() || raw.yaw_offset.abs() > MAX_YAW_RAD {
        return Err(format!("xr.yawOffset must be finite within ±{MAX_YAW_RAD} rad"));
    }
    Ok(Some(XrState {
        space: raw.space,
        yaw_offset: (raw.yaw_offset * POS_SCALE).round() as i32,
        head: raw.head.map(|p| quantize_pose(p, "head")).transpose()?,
        left: raw.left.map(|c| quantize_controller(c, "left")).transpose()?,
        right: raw
            .right
            .map(|c| quantize_controller(c, "right"))
            .transpose()?,
    }))
}

/// Returns whether an incoming `xr` field changes the committed XR state.
pub fn input_changes(current: &Option<XrState>, field: Option<&Value>) -> bool {
    match field {
        None => false,
        Some(v) => match parse_opt(v) {
            Ok(parsed) => *current != parsed,
            Err(_) => true,
        },
    }
}

/// Merge normalized XR controller & hand actions into `f.input`, `f.pressed`,
/// and `f.released` so gameplay scripts can inspect XR via either `f.input` or
/// `f.xr` deterministically.
pub fn merge_actions(
    current: Option<&XrState>,
    previous: Option<&XrState>,
    held: &mut serde_json::Map<String, Value>,
    pressed: &mut serde_json::Map<String, Value>,
    released: &mut serde_json::Map<String, Value>,
) {
    if current.is_none() && previous.is_none() {
        return;
    }
    let side_axes = |prefix: &str,
                     now: Option<&XrController>,
                     prev: Option<&XrController>,
                     held: &mut serde_json::Map<String, Value>,
                     pressed: &mut serde_json::Map<String, Value>,
                     released: &mut serde_json::Map<String, Value>| {
        let mut emit_axis = |suffix: &str, cur: i16, old: i16| {
            let name = format!("{prefix}{suffix}");
            if held.contains_key(&name) {
                return;
            }
            if cur != 0 {
                held.insert(name.clone(), json!(cur as f64 / UNIT_SCALE));
            }
            if cur != 0 && old == 0 {
                pressed.entry(name.clone()).or_insert(json!(true));
            } else if cur == 0 && old != 0 {
                released.entry(name).or_insert(json!(true));
            }
        };
        let (t_now, t_old) = (
            now.map_or(0, |c| c.trigger as i16),
            prev.map_or(0, |c| c.trigger as i16),
        );
        emit_axis("Trigger", t_now, t_old);
        let (s_now, s_old) = (
            now.map_or(0, |c| c.squeeze as i16),
            prev.map_or(0, |c| c.squeeze as i16),
        );
        emit_axis("Squeeze", s_now, s_old);
        let (p_now, p_old) = (
            now.map_or(0, |c| c.pinch_u16() as i16),
            prev.map_or(0, |c| c.pinch_u16() as i16),
        );
        emit_axis("Pinch", p_now, p_old);
        let (sel_now, sel_old) = (
            if now.is_some_and(XrController::select_active) {
                1000
            } else {
                0
            },
            if prev.is_some_and(XrController::select_active) {
                1000
            } else {
                0
            },
        );
        emit_axis("Select", sel_now, sel_old);
        let (pri_now, pri_old) = (
            if now.is_some_and(XrController::primary_down) {
                1000
            } else {
                0
            },
            if prev.is_some_and(XrController::primary_down) {
                1000
            } else {
                0
            },
        );
        emit_axis("Primary", pri_now, pri_old);
        let (sec_now, sec_old) = (
            if now.is_some_and(XrController::secondary_down) {
                1000
            } else {
                0
            },
            if prev.is_some_and(XrController::secondary_down) {
                1000
            } else {
                0
            },
        );
        emit_axis("Secondary", sec_now, sec_old);
    };
    side_axes(
        "xrLeft",
        current.and_then(|x| x.left.as_ref()),
        previous.and_then(|x| x.left.as_ref()),
        held,
        pressed,
        released,
    );
    side_axes(
        "xrRight",
        current.and_then(|x| x.right.as_ref()),
        previous.and_then(|x| x.right.as_ref()),
        held,
        pressed,
        released,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(src: &str) -> Run {
        let mut p = fixtures::example();
        p.game.armies.clear();
        p.game.play = Some(Play::default());
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,1.6,3]},"Camera":{"target":[0,1.6,0],"fov":50}}},
                {"id":"mover","name":"Actor","components":{"Driver":{}}}
            ]
        }))
        .unwrap();
        p.scripts.insert(p.game.rules.clone(), src.into());
        Run::new(&p, &cook_rules(src).unwrap(), 119, 0).unwrap()
    }

    fn sample_xr(trigger: f64, pinch: f64, pinching: bool, x: f64) -> Value {
        let half = std::f64::consts::FRAC_PI_4;
        let qy = [0.0, half.sin(), 0.0, half.cos()];
        json!({
            "space": "local-floor",
            "yawOffset": 0.5236,
            "head": { "position": [0.0, 1.65, 0.0], "orientation": [0.0, 0.0, 0.0, 1.0] },
            "left": {
                "aim": { "position": [-0.25, 1.15, -0.35], "orientation": [0.0, 0.0, 0.0, 1.0] },
                "grip": { "position": [-0.25, 1.12, -0.30], "orientation": [0.0, 0.0, 0.0, 1.0] },
                "trigger": 0.0,
                "squeeze": 0.4,
                "thumbstick": [0.5, -0.25],
                "buttons": 16,
                "hand": {
                    "wrist": { "position": [-0.24, 1.10, -0.28], "orientation": [0.0, 0.0, 0.0, 1.0] },
                    "thumbTip": { "position": [-0.21, 1.16, -0.36], "orientation": [0.0, 0.0, 0.0, 1.0] },
                    "indexTip": { "position": [-0.20, 1.17, -0.37], "orientation": [0.0, 0.0, 0.0, 1.0] },
                    "pinch": pinch,
                    "pinching": pinching
                }
            },
            "right": {
                "aim": { "position": [x, 1.2, -0.4], "orientation": qy },
                "grip": { "position": [x, 1.18, -0.35], "orientation": qy },
                "trigger": trigger,
                "squeeze": 0.0,
                "thumbstick": [0.0, 0.0],
                "buttons": if trigger > 0.5 { 1 } else { 0 },
                "select": trigger > 0.5
            }
        })
    }

    #[test]
    fn non_xr_games_serialize_without_xr_field() {
        let mut r = start("return {step(f){return {state:{hasXr:!!f.xr,tick:f.tick}}}}");
        r.advance(3).unwrap();
        let play = r.state.play.as_ref().unwrap();
        assert!(play.xr.is_none());
        assert_eq!(play.state["hasXr"], json!(false));
        assert!(serde_json::to_value(play).unwrap().get("xr").is_none());
    }

    #[test]
    fn xr_6dof_poses_hand_pinch_and_deterministic_replay() {
        let src = r#"return {step(f){
            const s = { ...f.state }
            s.selectEdges = (s.selectEdges || 0) + (f.xr?.right?.pressed?.select ? 1 : 0)
            s.pinchEdges = (s.pinchEdges || 0) + (f.xr?.left?.pressed?.pinch ? 1 : 0)
            s.inputPinchEdges = (s.inputPinchEdges || 0) + (f.pressed.xrLeftPinch ? 1 : 0)
            s.releaseEdges = (s.releaseEdges || 0) + (f.xr?.right?.released?.select ? 1 : 0)
            if (f.xr) {
                s.space = f.xr.space
                s.headY = f.xr.head.position[1]
                s.aimX = f.xr.right.aim.position[0]
                s.aimDirX = f.xr.right.aim.direction[0]
                s.leftPinch = f.input.xrLeftPinch || 0
                s.rightTrigger = f.input.xrRightTrigger || 0
                s.leftPrimary = !!f.input.xrLeftPrimary
            } else {
                s.cleared = true
            }
            const out = { state: s }
            if (f.xr?.right?.pressed?.select) {
                out.rumble = [{ hand: "right", strong: 0.75, weak: 0.25, ticks: 8 }]
            }
            return out
        }}"#;
        let mut r = start(src);
        // Tick 1: XR active, right trigger down, left hand not pinching.
        r.control(json!({"xr": sample_xr(0.85, 0.0, false, 0.30)})).unwrap();
        r.advance(2).unwrap();
        let s2 = &r.state.play.as_ref().unwrap().state;
        assert_eq!(s2["space"], "local-floor");
        assert!((s2["headY"].as_f64().unwrap() - 1.65).abs() < 1e-4);
        assert!((s2["aimX"].as_f64().unwrap() - 0.30).abs() < 1e-4);
        // 90 deg yaw about +Y turns forward (0,0,-1) to (-1,0,0).
        assert!((s2["aimDirX"].as_f64().unwrap() + 1.0).abs() < 1e-3);
        assert_eq!(s2["selectEdges"], 1);
        assert_eq!(s2["leftPrimary"], true);
        assert!((s2["rightTrigger"].as_f64().unwrap() - 0.85).abs() < 1e-3);

        // Tick 3: identical XR payload does not emit a redundant command.
        let count_before = r.inputs.values().map(Vec::len).sum::<usize>();
        r.control(json!({"xr": sample_xr(0.85, 0.0, false, 0.30)})).unwrap();
        assert_eq!(r.inputs.values().map(Vec::len).sum::<usize>(), count_before);

        // Tick 3: release right trigger, engage left hand pinch, move right aim X.
        r.control(json!({"xr": sample_xr(0.0, 0.92, true, 0.45)})).unwrap();
        r.advance(2).unwrap();
        let s4 = &r.state.play.as_ref().unwrap().state;
        assert_eq!(s4["releaseEdges"], 1);
        assert_eq!(s4["pinchEdges"], 1);
        assert_eq!(s4["inputPinchEdges"], 1);
        assert!((s4["leftPinch"].as_f64().unwrap() - 0.92).abs() < 1e-3);
        assert!((s4["aimX"].as_f64().unwrap() - 0.45).abs() < 1e-4);

        // Tick 5: exit XR cleanly with `xr: null`.
        r.control(json!({"xr": null})).unwrap();
        r.advance(2).unwrap();
        assert_eq!(r.state.play.as_ref().unwrap().state["cleared"], true);
        assert!(r.state.play.as_ref().unwrap().xr.is_none());

        // Per-hand haptic event emitted on tick 1.
        let haptics: Vec<_> = r.events.iter().filter(|e| e.kind == "haptic").collect();
        assert_eq!(haptics.len(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(&haptics[0].detail).unwrap(),
            json!({"strong": 0.75, "weak": 0.25, "ticks": 8, "hand": "right"})
        );

        // Bit-for-bit deterministic replay via recording, seek, and restore.
        let end_digest = r.state.digest();
        let rec = r.recording();
        r.seek(2).unwrap();
        r.advance(4).unwrap();
        assert_eq!(r.state.digest(), end_digest);
        r.restore(&rec).unwrap();
        assert_eq!(r.state.digest(), end_digest);
        assert_eq!(r.events.iter().filter(|e| e.kind == "haptic").count(), 1);
    }

    #[test]
    fn invalid_xr_input_is_rejected() {
        let mut r = start("return {step(f){return {state:{}}}}");
        for bad in [
            json!({"xr": "nope"}),
            json!({"xr": {"unknown": 1}}),
            json!({"xr": {"head": {"position": [0, 0, 0], "orientation": [0, 0, 0, 2]}}}),
            json!({"xr": {"head": {"position": [5000, 0, 0], "orientation": [0, 0, 0, 1]}}}),
            json!({"xr": {"right": {"trigger": 1.5}}}),
            json!({"xr": {"left": {"thumbstick": [2.0, 0.0]}}}),
            json!({"xr": {"space": "bounded-floor"}}),
        ] {
            assert!(r.control(bad.clone()).is_err(), "accepted {bad}");
        }
    }
}
