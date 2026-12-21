//! Tear model-based test host (`pe-tear`) for PsychoEngine.
//!
//! Serves stateful and concurrent MBT models over Tear's host protocol.
//! Run with `tear/run.sh`:
//!   tear/run.sh --test store-concurrent --runs 100
//!   tear/run.sh --test store-concurrent --plant-bug
//!   tear/run.sh --test store-concurrent --replay tpbt1_...

mod cinema_runner;
mod daemon_mcp;
mod network_room;
mod packages_concurrent;
mod renderer_state;
mod store_concurrent;
mod ui_state;
mod world_sim;

fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    let mut all: Vec<Box<dyn tear_host::ErasedTest>> = Vec::new();
    all.extend(store_concurrent::tests());
    all.extend(daemon_mcp::tests());
    all.extend(network_room::tests());
    all.extend(world_sim::tests());
    all.extend(packages_concurrent::tests());
    all.extend(renderer_state::tests());
    all.extend(ui_state::tests());
    all.extend(cinema_runner::tests());
    all
}

fn main() {
    let all = tests();
    if std::env::args().nth(1).as_deref() == Some("--count") {
        println!("{}", all.len());
        return;
    }
    if let Err(err) = tear_host::serve_tests(all) {
        eprintln!("pe-tear: {err}");
        std::process::exit(1);
    }
}
