use engine::network::mesh::soak::{SoakConfig, run_multi_process_soak};
use std::path::PathBuf;

#[test]
fn multi_process_204_seat_mesh_soak_with_hot_split_and_failover() {
    let config = SoakConfig {
        seats: 204,
        duration_secs: 4,
        tick_hz: 30,
        split_seats: 120,
        trigger_failover: true,
        enable_datagrams: false,
        pe_binary: Some(PathBuf::from(env!("CARGO_BIN_EXE_engine"))),
        project_dir: None,
    };

    let report = run_multi_process_soak(&config)
        .expect("multi-process 204-seat mesh soak with hot-split and failover");

    eprintln!(
        "{}",
        serde_json::to_string_pretty(&report).expect("serialize SoakReport JSON")
    );

    assert_eq!(report.seats_requested, 204);
    assert_eq!(report.seats_connected, 204);
    assert!(
        report.processes_spawned >= 5,
        "expected at least 5 spawned OS processes, got {}",
        report.processes_spawned
    );
    assert_eq!(
        report.unexpected_disconnects, 0,
        "expected zero unexpected WebSocket disconnects during hot-split and failover"
    );
    assert_eq!(
        report.wire_net_id_pops, 0,
        "expected zero wire NetID pops across shard handoffs and crash recovery"
    );
    assert_eq!(
        report.failovers_triggered, 1,
        "expected mid-soak shard crash failover to be triggered"
    );
    assert!(
        report.total_binary_frames_received >= 204,
        "expected at least 204 decoded 0xB1 binary frames, got {}",
        report.total_binary_frames_received
    );
    assert!(
        report.topology_version_end > report.topology_version_start,
        "expected live hot-split and/or failover to advance topology version (start={}, end={})",
        report.topology_version_start,
        report.topology_version_end
    );
    assert!(
        report.proxy_bandwidth_bytes_per_sec > 0.0,
        "expected positive proxy bandwidth, got {}",
        report.proxy_bandwidth_bytes_per_sec
    );
}
