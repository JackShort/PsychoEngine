//! Bounded, stateless visual grid. A field is reconstructed from an
//! instance's committed clock and controls before particles sample it.
use super::*;
use presentation::WORDS;
const LIMIT: usize = 4;
const BASE: usize = EMITTERS * WORDS;
const STRIDE: usize = WORDS + 8;
const CELLS: usize = 64;
const TILE: usize = (CELLS + 2) * 16;

fn instance_slot(handle: u32) -> usize {
    (handle.wrapping_sub(1) & 255) as usize
}

pub(super) fn request(s: &System, a: &Value) -> Check<Value> {
    let emitter = s.emitter(string(a, "grid")?)? as usize;
    let grid = s
        .grids
        .keys()
        .position(|&i| i == emitter)
        .ok_or("grid: select an emitter with presentation.grid")?;
    let slot = instance_slot(uint(a, "handle", 0, 1, u32::MAX)?);
    if slot >= sim::INSTANCES {
        return Err("grid: supply the live instance handle".into());
    }
    let offset = TILE * (sim::INSTANCES * grid + slot);
    Ok(json!({"plugin":"vfx","resource":"fields","x":offset,"y":0,"width":TILE,"height":1}))
}

/// A slot can be reused. Pair every live tile with the matching committed
/// handle query and clock, and ignore payload bytes under a zero marker.
#[cfg(feature = "author")]
pub(super) fn observe(
    s: &System,
    c: &Value,
    tick: u32,
    frame: u32,
    instances: &Value,
) -> Check<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if c["gpuFrame"] != frame
        || c["tick"] != tick
        || c["y"] != 0
        || c["width"] != TILE
        || c["height"] != 1
    {
        return Err("expected one complete grid tile from this frame and tick".into());
    }
    let offset = uint(
        c,
        "x",
        u32::MAX,
        0,
        (LIMIT * sim::INSTANCES * TILE - 1) as u32,
    )? as usize;
    if offset % TILE != 0 {
        return Err("misaligned grid tile".into());
    }
    let slot = offset / TILE % sim::INSTANCES;
    let (&i, grid) = s
        .grids
        .iter()
        .nth(offset / TILE / sim::INSTANCES)
        .ok_or("grid outside this plan")?;
    let mut result =
        json!({"emitter":s.names[i],"instanceSlot":slot,"tick":tick,"frame":frame,"offset":offset});
    if let Some(message) = c["unavailable"].as_str() {
        result["unavailable"] = json!(message);
        return Ok(result);
    }
    let mut matches = instances.as_array().into_iter().flatten().filter(|row| {
        row["handle"]
            .as_u64()
            .is_some_and(|v| v <= u32::MAX as u64 && instance_slot(v as u32) == slot)
    });
    let row = matches
        .next()
        .ok_or("missing guest inspect query for grid slot")?;
    if matches.next().is_some() {
        return Err("ambiguous guest handle for grid slot".into());
    }
    result["handle"] = row["handle"].clone();
    let v = &row["value"];
    if v["status"] != sim::ACCEPTED {
        result["unavailable"] = json!("guest did not confirm this handle");
        return Ok(result);
    }
    if v["effect"] != s.plan.members[i] {
        return Err("grid and handle belong to different effects".into());
    }
    let data = string(c, "data")?;
    if c["bytes"] != TILE
        || c["encoding"] != "base64"
        || c["byteOrder"] != "little"
        || data.len() != 4 * TILE / 3
    {
        return Err("expected little-endian base64 grid tile".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "bad grid bytes")?;
    if bytes.len() != TILE {
        return Err("truncated grid".into());
    }
    let values = bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect::<Vec<_>>();
    let marker = values[7];
    if marker == 0. {
        result["applied"] = json!(false);
        result["reason"] = json!(if v["reducedFlash"] == true {
            "reducedFlash"
        } else {
            "dormant"
        });
        return Ok(result);
    }
    let age = v["ageTicks"]
        .as_u64()
        .filter(|x| *x <= u32::MAX as u64)
        .ok_or("missing instance clock")?;
    if v["reducedFlash"] != false
        || values[..3] != grid.origin
        || values[3] != grid.plane as f32
        || values[4..6] != grid.extent
        || values[6] != age as f32 * sim::DT
    {
        return Err("grid metadata differs from plan or committed instance".into());
    }
    if marker == -1. {
        result["unavailable"] = json!("grid program failed. Display bypassed");
        return Ok(result);
    }
    if marker != (grid.program.words[1] as usize * CELLS) as f32
        || values[8..]
            .iter()
            .any(|x| !x.is_finite() || x.abs() > 10000.01)
    {
        return Err("invalid grid marker or cell payload".into());
    }
    result["applied"] = json!(true);
    result["instanceTick"] = json!(age);
    result["cells"] = json!(values[8..].chunks_exact(4).collect::<Vec<_>>());
    Ok(result)
}

pub(super) struct Grid {
    program: ir::Program,
    origin: Vec3,
    extent: [f32; 2],
    plane: u32,
    iterations: u32,
}

pub(super) fn compile(s: &mut System, i: usize, def: &Value) -> Check<()> {
    if s.grids.len() >= LIMIT {
        return Err(format!(
            "up to {LIMIT} grids per plan, including linked members"
        ));
    }
    fields(
        def,
        "version stage id plane origin extent iterations source inputs writes",
    )?;
    if def["version"] != 1 || def["stage"] != "grid" {
        return Err("expected version 1 and stage grid".into());
    }
    let id = name(string(def, "id")?)?;
    let plane = selector(def, "plane", "xy xz yz", "xy")?;
    let origin = xyz(def, "origin", [0.; 3])?;
    let extent: [f32; 2] = vector(&def["extent"], "extent")?;
    if extent.iter().any(|&v| v < 0.001) {
        return Err("extent: both axes must span at least 0.001 m".into());
    }
    let iterations = uint(def, "iterations", 0, 0, 4)?;
    if def["writes"] != json!(["field"]) {
        return Err("writes: declare [\"field\"] and return a vec4".into());
    }
    let mut module = def.clone();
    for key in ["plane", "origin", "extent", "iterations"] {
        module.as_object_mut().unwrap().remove(key);
    }
    let slot = s.grids.len();
    let offset = BASE + slot * STRIDE;
    let (program, meta) = presentation::program(&module, &s.definitions, offset, true, false)?;
    s.info[i]["presentation"]["grid"] = json!({
        "id":id,"version":1,"stage":"grid","slot":slot,
        "execution":"WebGPU update before publish. Derived visual values only.",
        "dependencies":["looks","controls"],"output":"fields","consumer":"publish",
        "dimensions":[8,8],"origin":origin,"extent":extent,"plane":(["xy","xz","yz"][plane as usize]),
        "sample":"bilinear at committed world position, clamp edges",
        "filter":{"iterations":iterations,"center":0.5,"perAxialNeighbor":0.125,"boundary":"clamp"},
        "bounds":[-10000,10000],"sourceMap":meta["sourceMap"],
        "inputs":meta["inputs"],"reads":meta["reads"],"writes":meta["writes"],
        "instructions":program.words[1],"perInstance":{"cells":CELLS,
            "programInstructions":CELLS*program.words[1] as usize,"filterCells":CELLS*iterations as usize},
        "storage":{"resource":"fields","tileBytes":TILE,"firstByte":slot*TILE*sim::INSTANCES,
            "instanceStride":TILE,"headerBytes":32,"format":"vec4f, x fastest"},
        "clock":"instance tick / 60, held on pause","reducedFlash":"bypass",
        "reference":"previewDisplay with instanceTick","stateful":false
    });
    s.grids.insert(
        i,
        Grid {
            program,
            origin,
            extent,
            plane,
            iterations,
        },
    );
    s.plan.flags |= VISUAL_GRID;
    Ok(())
}

pub(super) fn append(s: &System, words: &mut Vec<u32>) {
    if s.grids.is_empty() {
        return;
    }
    words.resize(BASE + STRIDE * s.grids.len(), 0);
    for (slot, (&i, grid)) in s.grids.iter().enumerate() {
        words[i * WORDS + 6] = slot as u32 + 1;
        let start = BASE + slot * STRIDE;
        let dst = &mut words[start..start + STRIDE];
        presentation::encode(&grid.program, dst);
        let meta = &mut dst[WORDS..];
        meta[..3].copy_from_slice(&grid.origin.map(f32::to_bits));
        meta[3] = grid.plane;
        meta[4..6].copy_from_slice(&grid.extent.map(f32::to_bits));
        meta[6] = grid.iterations;
        meta[7] = s.plan.visual_owner(s.plan.members[i]);
    }
}

fn mix(a: Vec4, b: Vec4, t: f32) -> Vec4 {
    core::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}
impl Grid {
    pub(super) fn sample(
        &self,
        position: Vec3,
        tick: u32,
        params: &[Vec4],
    ) -> Check<(Vec4, Value)> {
        let axes = [[0, 1], [0, 2], [1, 2]][self.plane as usize];
        let age = tick as f32 * sim::DT;
        let mut data = [[0.; 4]; CELLS];
        for (j, dst) in data.iter_mut().enumerate() {
            let mut p = ir::Particle {
                age,
                position: self.origin,
                ..ir::Particle::default()
            };
            for (k, cell) in [j % 8, j / 8].into_iter().enumerate() {
                p.position[axes[k]] += self.extent[k] * (cell as f32 / 7.);
            }
            if !ir::evaluate_bound(&self.program, &mut p, sim::DT, j as u32, params) {
                return Err(format!("grid: non-finite result at cell {j}"));
            }
            *dst = p.attrs;
        }
        let initial = data;
        for _ in 0..self.iterations {
            let prev = data;
            for (j, dst) in data.iter_mut().enumerate() {
                let x = j % 8;
                let y = j / 8;
                let ids = [
                    x.saturating_sub(1) + 8 * y,
                    (x + 1).min(7) + 8 * y,
                    x + 8 * y.saturating_sub(1),
                    x + 8 * (y + 1).min(7),
                ];
                *dst = core::array::from_fn(|k| {
                    let [a, b, c, d] = ids.map(|i| prev[i][k]);
                    prev[j][k] * 0.5 + ((a + b) + (c + d)) * 0.125
                });
            }
        }
        let uv: [f32; 2] = core::array::from_fn(|k| {
            let d = position[axes[k]] - self.origin[axes[k]];
            (d / self.extent[k]).clamp(0., 1.) * 7.
        });
        let [x, y] = uv.map(|v| v as usize);
        let row = |j: usize| {
            mix(
                data[x + 8 * j],
                data[(x + 1).min(7) + 8 * j],
                uv[0] - x as f32,
            )
        };
        let sampled = mix(row(y), row((y + 1).min(7)), uv[1] - y as f32);
        Ok((
            sampled,
            json!({"applied":true,"instanceTick":tick,"seconds":age,
            "initial":&initial[..],"cells":&data[..],"coordinate":uv,"sample":sampled}),
        ))
    }
}
