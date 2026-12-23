//! Shared fixtures for the network unit tests: a scripted room that needs no
//! project database, with one named axis per seat.
use super::*;

pub(super) const AXIS_SCRIPT: &str = r#"return {step(f){
    const state = {ticks: (f.state.ticks || 0) + 1};
    for (const name of Object.keys(f.input)) { state[name] = f.input[name]; }
    return {state};
}}"#;

pub(super) fn scripted_source(src: &str) -> Source {
    let mut project = project::template("blank").unwrap();
    project.game.play.as_mut().unwrap().sdk = None;
    project.scripts.insert(project.game.rules.clone(), src.into());
    let code = world::cook_rules(src).unwrap();
    Source {
        project,
        code,
        seal: "test-seal".into(),
    }
}

/// One axis per seat, named `p0`, `p1` and so on.
pub(super) fn axis_seats(count: usize) -> Vec<Seat> {
    (0..count)
        .map(|i| Seat {
            axes: vec![format!("p{i}")],
            entities: vec![],
            ui: false,
            team: None,
        })
        .collect()
}

pub(super) fn scripted_config(source: &Source, seats: Vec<Seat>) -> Config {
    let run = source.run(7).unwrap();
    let compact_inputs = seats.len() > world::network_view::MAX_V1_FIELDS;
    let diagnostics = if seats.len() > DIAGNOSTICS_AUTO_OFF_SEATS {
        DiagnosticsMode::Off
    } else {
        DiagnosticsMode::All
    };
    Config {
        build: "test-build".into(),
        revision: "rev1".into(),
        seal: source.seal.clone(),
        simulation: run.simulation,
        seed: 7,
        seats,
        portable_inputs: true,
        snapshot_ticks: 1,
        max_prediction: 8,
        grace_ticks: 2,
        lag_ticks: 12,
        link: Impairment::default(),
        mode: ReplicationMode::Lockstep,
        diagnostics,
        diagnostics_sample: DEFAULT_DIAGNOSTICS_SAMPLE,
        relevancy: None,
        compact_inputs,
        checkpoint_journal: false,
        retain_recording: false,
        checkpoint_bytes: 0,
        checkpoint_ops: 0,
        shard_id: None,
        shard_topology: None,
        shard_secret: None,
    }
}

pub(super) fn scripted_room(source: &Source, seats: usize) -> Room {
    Room::new(scripted_config(source, axis_seats(seats)), source).unwrap()
}

pub(super) fn join(room: &mut Room, source: &Source, client: &str, seat: usize) -> Result<Value> {
    let handshake = room.config.handshake();
    room.apply(
        source,
        "network.join",
        &json!({"client":client,"seat":seat,"handshake":handshake}),
    )
}
