use glam::{Quat, Vec2, Vec3, Vec4};
use pe_macros::{PluginComponent, PluginState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::plugin::{ComponentSchemaDesc, PluginState as PluginStateTrait};

/// Buoyancy controller for rigid hulls in fluid volumes.
/// Samples water height across configured pontoons.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HullBuoyancy {
    /// Total mass in kilograms.
    #[pe(min = 0.5, max = 50000.0)]
    hull_mass: f32,
    /// Double-precision density override.
    #[pe(min = -10.5, max = 2500.25)]
    fluid_density: f64,
    /// Number of active pontoon probes.
    #[pe(min = 1, max = 32)]
    pontoon_count: u32,
    /// Signed buoyancy priority offset.
    #[pe(min = -16, max = 16)]
    priority_bias: i32,
    max_substeps: u64,
    slot_index: usize,
    enabled: bool,
    water_layer: String,
    #[serde(rename = "tagList")]
    tags: Vec<String>,
    #[pe(min = 0.0, max = 1.0)]
    drag_coefficients: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[pe(min = 0.0, max = 100.0)]
    optional_damping: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "debugLabel")]
    label: Option<String>,
    #[serde(skip)]
    _runtime_cache: u32,
}

#[allow(dead_code)]
#[derive(PluginComponent)]
#[pe(name = "SpatialAnchor", summary = "Explicitly overridden summary.")]
#[serde(rename_all = "camelCase")]
/// Doc comment that should be overridden by #[pe(summary = "...")].
struct AnchorComponent {
    /// 2D screen anchor.
    uv_anchor: Vec2,
    /// 3D local position in metres.
    #[pe(min = -1000.0f32, max = 1000.0f32)]
    local_position: glam::Vec3,
    /// Unqualified Vec3 direction.
    forward_dir: Vec3,
    /// Tint color RGBA.
    tint_rgba: Vec4,
    /// Orientation quaternion [x, y, z, w].
    local_rotation: glam::Quat,
    /// Waypoint path.
    waypoints: Vec<glam::Vec3>,
    /// Optional secondary orientation.
    fallback_rotation: Option<Quat>,
    /// Raw keyword field name.
    r#type: String,
}

const MAX_SLOTS: usize = 4;

#[allow(dead_code)]
#[derive(PluginComponent)]
struct ExtraTypesComponent {
    const_array: [u32; MAX_SLOTS],
    metadata: BTreeMap<String, f32>,
    nested_optional: Vec<Option<i32>>,
    extra: serde_json::Value,
    #[pe(min = 0u32, max = 1_000u32)]
    suffixed_bound: u32,
    #[pe(description = "Custom field description")]
    custom_desc: bool,
}

/// Marker component with no fields.
#[allow(dead_code)]
#[derive(PluginComponent)]
struct MarkerComponent;

#[derive(
    Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent, PluginState,
)]
#[serde(rename_all = "camelCase")]
/// Persistent weather state shared across ticks and checkpoints.
struct WeatherState {
    tick_counter: u64,
    #[pe(min = 0.0, max = 1.0)]
    rain_intensity: f32,
    wind_velocity: [f32; 3],
    zone_overrides: BTreeMap<String, f32>,
    active_storm: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginState)]
struct GenericState<T> {
    generation: u32,
    payload: T,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginState)]
enum ModeState {
    Idle,
    Active { target: String, progress: f32 },
}

#[test]
fn plugin_component_basic_metadata_serde_bounds_and_primitives() {
    assert_eq!(HullBuoyancy::COMPONENT_NAME, "HullBuoyancy");
    assert_eq!(
        HullBuoyancy::COMPONENT_SUMMARY,
        "Buoyancy controller for rigid hulls in fluid volumes.\nSamples water height across configured pontoons."
    );

    let schema = HullBuoyancy::component_schema();
    assert_eq!(schema["type"], json!("object"));
    assert_eq!(schema["title"], json!("HullBuoyancy"));
    assert_eq!(
        schema["description"],
        json!(
            "Buoyancy controller for rigid hulls in fluid volumes.\nSamples water height across configured pontoons."
        )
    );

    let props = schema["properties"].as_object().expect("properties object");
    assert!(!props.contains_key("_runtime_cache"));
    assert!(!props.contains_key("runtimeCache"));

    assert_eq!(
        props["hullMass"],
        json!({
            "type": "number",
            "minimum": 0.5,
            "maximum": 50000.0,
            "description": "Total mass in kilograms."
        })
    );
    assert_eq!(
        props["fluidDensity"],
        json!({
            "type": "number",
            "minimum": -10.5,
            "maximum": 2500.25,
            "description": "Double-precision density override."
        })
    );
    assert_eq!(
        props["pontoonCount"],
        json!({
            "type": "integer",
            "minimum": 1,
            "maximum": 32,
            "description": "Number of active pontoon probes."
        })
    );
    assert_eq!(
        props["priorityBias"],
        json!({
            "type": "integer",
            "minimum": -16,
            "maximum": 16,
            "description": "Signed buoyancy priority offset."
        })
    );
    assert_eq!(props["maxSubsteps"], json!({ "type": "integer" }));
    assert_eq!(props["slotIndex"], json!({ "type": "integer" }));
    assert_eq!(props["enabled"], json!({ "type": "boolean" }));
    assert_eq!(props["waterLayer"], json!({ "type": "string" }));
    assert_eq!(
        props["tagList"],
        json!({
            "type": "array",
            "items": { "type": "string" }
        })
    );
    assert_eq!(
        props["dragCoefficients"],
        json!({
            "type": "array",
            "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
            "minItems": 3,
            "maxItems": 3
        })
    );
    assert_eq!(
        props["optionalDamping"],
        json!({
            "type": "number",
            "minimum": 0.0,
            "maximum": 100.0
        })
    );
    assert_eq!(props["debugLabel"], json!({ "type": "string" }));

    // Option<T> fields are omitted from `required`; skipped fields are also omitted.
    assert_eq!(
        schema["required"],
        json!([
            "hullMass",
            "fluidDensity",
            "pontoonCount",
            "priorityBias",
            "maxSubsteps",
            "slotIndex",
            "enabled",
            "waterLayer",
            "tagList",
            "dragCoefficients"
        ])
    );

    // Ensure the struct still roundtrips through serde with matching JSON keys.
    let sample = HullBuoyancy {
        hull_mass: 120.0,
        fluid_density: 1025.0,
        pontoon_count: 4,
        priority_bias: -2,
        max_substeps: 8,
        slot_index: 1,
        enabled: true,
        water_layer: "ocean".into(),
        tags: vec!["boat".into()],
        drag_coefficients: [0.2, 0.4, 0.6],
        optional_damping: Some(1.5),
        label: Some("skiff".into()),
        _runtime_cache: 99,
    };
    let serialized: Value = serde_json::to_value(&sample).expect("serialize");
    for key in serialized.as_object().unwrap().keys() {
        assert!(
            props.contains_key(key),
            "serialized key `{key}` missing from component_schema properties"
        );
    }
}

#[test]
fn plugin_component_glam_types_overrides_and_raw_idents() {
    assert_eq!(AnchorComponent::COMPONENT_NAME, "SpatialAnchor");
    assert_eq!(
        AnchorComponent::COMPONENT_SUMMARY,
        "Explicitly overridden summary."
    );

    let schema = AnchorComponent::component_schema();
    assert_eq!(schema["title"], json!("SpatialAnchor"));
    assert_eq!(
        schema["description"],
        json!("Explicitly overridden summary.")
    );

    let props = schema["properties"].as_object().expect("properties");
    assert_eq!(
        props["uvAnchor"],
        json!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 2,
            "maxItems": 2,
            "description": "2D screen anchor."
        })
    );
    assert_eq!(
        props["localPosition"],
        json!({
            "type": "array",
            "items": { "type": "number", "minimum": -1000.0, "maximum": 1000.0 },
            "minItems": 3,
            "maxItems": 3,
            "description": "3D local position in metres."
        })
    );
    assert_eq!(
        props["forwardDir"],
        json!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 3,
            "maxItems": 3,
            "description": "Unqualified Vec3 direction."
        })
    );
    assert_eq!(
        props["tintRgba"],
        json!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 4,
            "maxItems": 4,
            "description": "Tint color RGBA."
        })
    );
    assert_eq!(
        props["localRotation"],
        json!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 4,
            "maxItems": 4,
            "description": "Orientation quaternion [x, y, z, w]."
        })
    );
    assert_eq!(
        props["waypoints"],
        json!({
            "type": "array",
            "items": {
                "type": "array",
                "items": { "type": "number" },
                "minItems": 3,
                "maxItems": 3
            },
            "description": "Waypoint path."
        })
    );
    assert_eq!(
        props["fallbackRotation"],
        json!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 4,
            "maxItems": 4,
            "description": "Optional secondary orientation."
        })
    );
    assert_eq!(
        props["type"],
        json!({
            "type": "string",
            "description": "Raw keyword field name."
        })
    );

    assert_eq!(
        schema["required"],
        json!([
            "uvAnchor",
            "localPosition",
            "forwardDir",
            "tintRgba",
            "localRotation",
            "waypoints",
            "type"
        ])
    );

    // Interoperates directly with world::plugin::ComponentSchemaDesc.
    let desc = ComponentSchemaDesc {
        name: AnchorComponent::COMPONENT_NAME,
        summary: AnchorComponent::COMPONENT_SUMMARY,
        schema: AnchorComponent::component_schema(),
    };
    assert_eq!(desc.name, "SpatialAnchor");
    assert_eq!(desc.summary, "Explicitly overridden summary.");
    assert_eq!(desc.schema["type"], json!("object"));
}

#[test]
fn plugin_component_extra_types_and_unit_struct() {
    let schema = ExtraTypesComponent::component_schema();
    let props = schema["properties"].as_object().expect("properties");
    assert_eq!(
        props["const_array"],
        json!({
            "type": "array",
            "items": { "type": "integer" },
            "minItems": 4,
            "maxItems": 4
        })
    );
    assert_eq!(
        props["metadata"],
        json!({
            "type": "object",
            "additionalProperties": { "type": "number" }
        })
    );
    assert_eq!(
        props["nested_optional"],
        json!({
            "type": "array",
            "items": { "type": "integer" }
        })
    );
    assert_eq!(props["extra"], json!({}));
    assert_eq!(
        props["suffixed_bound"],
        json!({
            "type": "integer",
            "minimum": 0,
            "maximum": 1000
        })
    );
    assert_eq!(
        props["custom_desc"],
        json!({
            "type": "boolean",
            "description": "Custom field description"
        })
    );

    assert_eq!(MarkerComponent::COMPONENT_NAME, "MarkerComponent");
    assert_eq!(
        MarkerComponent::COMPONENT_SUMMARY,
        "Marker component with no fields."
    );
    assert_eq!(
        MarkerComponent::component_schema(),
        json!({
            "type": "object",
            "title": "MarkerComponent",
            "description": "Marker component with no fields.",
            "properties": {},
            "required": []
        })
    );
}

/// Either one number or several: no type that the macro knows.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
struct OneOrMany(Vec<u32>);

impl OneOrMany {
    fn schema() -> serde_json::Value {
        json!({"anyOf": [{"type": "integer"}, {"type": "array", "items": {"type": "integer"}}]})
    }
}

#[derive(Clone, Debug, Default, PluginComponent)]
#[allow(dead_code)]
struct CustomSchemaComponent {
    /// Parts that hang together.
    #[pe(schema = "OneOrMany::schema")]
    group: OneOrMany,
    #[pe(schema = "OneOrMany::schema")]
    spare: Option<OneOrMany>,
}

#[test]
fn plugin_component_field_schema_function() {
    let schema = CustomSchemaComponent::component_schema();
    let kinds = json!([{"type": "integer"}, {"type": "array", "items": {"type": "integer"}}]);
    assert_eq!(
        schema["properties"],
        json!({
            "group": {"anyOf": kinds, "description": "Parts that hang together."},
            "spare": {"anyOf": kinds},
        })
    );
    assert_eq!(schema["required"], json!(["group"]));
}

#[test]
fn plugin_state_downcast_clone_snapshot_restore_and_errors() {
    let mut overrides = BTreeMap::new();
    overrides.insert("harbor".into(), 0.75);
    overrides.insert("ridge".into(), 0.25);

    let initial = WeatherState {
        tick_counter: 420,
        rain_intensity: 0.65,
        wind_velocity: [3.5, 0.0, -1.25],
        zone_overrides: overrides,
        active_storm: Some("squall_north".into()),
    };

    // Works alongside #[derive(PluginComponent)] on the same type.
    assert_eq!(WeatherState::COMPONENT_NAME, "WeatherState");
    assert_eq!(
        WeatherState::component_schema()["properties"]["rainIntensity"]["maximum"],
        json!(1.0)
    );

    let mut boxed: Box<dyn PluginStateTrait> = Box::new(initial.clone());

    // as_any immutable downcast
    let downcast = boxed
        .as_any()
        .downcast_ref::<WeatherState>()
        .expect("downcast to WeatherState");
    assert_eq!(downcast, &initial);
    assert!(boxed.as_any().downcast_ref::<ModeState>().is_none());

    // snapshot determinism and digest stability
    let snap_a = boxed.snapshot();
    let snap_b = initial.snapshot();
    assert_eq!(snap_a, snap_b);
    assert_eq!(boxed.digest(), world::digest(&snap_a));

    // clone_box independence
    let mut cloned = boxed.clone_box();
    let cloned_via_trait = boxed.clone();
    assert_eq!(cloned.snapshot(), snap_a);
    assert_eq!(cloned_via_trait.snapshot(), snap_a);

    // as_any_mut mutation affects only the mutated instance
    {
        let state_mut = cloned
            .as_any_mut()
            .downcast_mut::<WeatherState>()
            .expect("mut downcast");
        state_mut.tick_counter = 999;
        state_mut.rain_intensity = 0.0;
        state_mut.active_storm = None;
    }
    assert_ne!(cloned.snapshot(), snap_a);
    assert_eq!(
        boxed
            .as_any()
            .downcast_ref::<WeatherState>()
            .unwrap()
            .tick_counter,
        420
    );

    // restore roundtrip brings mutated state back to exact initial value
    cloned.restore(&snap_a).expect("restore valid snapshot");
    assert_eq!(
        cloned.as_any().downcast_ref::<WeatherState>().unwrap(),
        &initial
    );
    assert_eq!(cloned.snapshot(), snap_a);
    assert_eq!(cloned.digest(), boxed.digest());

    // restore error handling: invalid UTF-8, truncated JSON, wrong JSON shape, missing fields
    for corrupt in [
        &[0xffu8, 0xfe, 0xfd][..],
        b"{not valid json",
        b"12345",
        b"{}",
        b"null",
    ] {
        let err = boxed
            .restore(corrupt)
            .expect_err("corrupt snapshot must return Err without panicking");
        assert!(!err.is_empty());
        // Existing state must remain intact after failed restore.
        assert_eq!(
            boxed.as_any().downcast_ref::<WeatherState>().unwrap(),
            &initial
        );
    }
}

#[test]
fn plugin_state_supports_generics_and_enums() {
    let mut gen_state: Box<dyn PluginStateTrait> = Box::new(GenericState {
        generation: 7,
        payload: vec![1i32, 2, 3],
    });
    let bytes = gen_state.snapshot();
    let mut target = GenericState {
        generation: 0,
        payload: Vec::<i32>::new(),
    };
    target.restore(&bytes).expect("restore generic state");
    assert_eq!(target.generation, 7);
    assert_eq!(target.payload, vec![1, 2, 3]);
    assert!(gen_state.restore(b"{\"generation\":\"bad\"}").is_err());

    let mut mode = ModeState::Active {
        target: "beacon_1".into(),
        progress: 0.5,
    };
    let mode_bytes = mode.snapshot();
    let mut restored_mode = ModeState::Idle;
    restored_mode.restore(&mode_bytes).expect("restore enum");
    assert_eq!(restored_mode, mode);
    assert!(mode.restore(b"{\"UnknownVariant\":true}").is_err());
}
