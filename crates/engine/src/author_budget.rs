// The journal records background progress separately from the gameplay clock.
use super::*;
use crate::service::Service;
pub fn profiles() -> Value {
    json!({"interactive":{"steps":10_000_000,"heapMiB":64,"timeoutMs":190000},
           "background":{"steps":100_000_000,"heapMiB":128,"timeoutMs":600000}})
}
pub(crate) fn budget(a: &Value, background: bool) -> Result<Limits> {
    let defaults = profiles();
    let profile = if background {
        "background"
    } else {
        "interactive"
    };
    let d = &defaults[profile];
    let steps = a.int("maxSteps", d.int("steps", 0)?)?;
    let heap = a.int("heapMiB", d.int("heapMiB", 0)?)?;
    let timeout = a.int("timeoutMs", d.int("timeoutMs", 0)?)?;
    let (s, h, t) = if background {
        (500_000_000, 512, 1_800_000)
    } else {
        (20_000_000, 128, 190_000)
    };
    ensure!(
        (1..=s).contains(&steps) && (1..=h).contains(&heap) && (1..=t).contains(&timeout),
        "{profile} needs positive budgets up to {s} steps, {h} MiB and {t} ms. Use script.submit for long jobs."
    );
    Ok(Limits {
        max_steps: Some(steps.into()),
        timeout_ms: Some(timeout.into()),
        clock: psychoscript::Clock::ThreadCpu,
        slice_ms: Some(if background { 120000 } else { 10000 }),
        max_heap_bytes: Some(u64::from(heap) * 1024 * 1024),
        max_objects: Some(heap as usize * 6250),
        max_source_bytes: Some(4 * 1024 * 1024 + 64 * 1024),
        max_output_bytes: Some(1024 * 1024),
        max_result_bytes: Some(32 * 1024 * 1024),
        max_value_depth: Some(256),
        names: psychoscript::LimitNames { max_objects: Some("heapMiB"), max_heap_bytes: Some("heapMiB"), ..Default::default() },
        ..Default::default()
    })
}

pub fn background(
    db: &Db,
    s: &Session,
    a: &Value,
    revision: &str,
    id: &str,
    lease: &str,
    service: Service,
) -> Result<Value> {
    let mut request = a.clone();
    request["requestKey"] = json!(format!("{id}/program"));
    let (root, actor, job, lease) = (
        db.root.clone(),
        s.actor.clone(),
        id.to_owned(),
        lease.to_owned(),
    );
    let (job_id, ticket) = (job.clone(), lease.clone());
    let start = Instant::now();
    let invoke = Arc::new(move |op: &str, arg: Value| -> Result<Value> {
        let db = Db::open(&root, &actor)?;
        let sql = &db.sql;
        if op == "script.checkpoint" {
            let percent = arg.int("percent", 101)?;
            ensure!(
                percent <= 100 && arg.to_string().len() <= 65536,
                "checkpoint requires 0..100 percent and at most 64 KiB"
            );
            let progress = json!({"percent":percent,"checkpoint":arg["data"],"elapsedMs":start.elapsed().as_millis() as u64});
            ensure!(
                sql.execute(
                    "update jobs set result=?,updated=? where id=? and lease=? and state='running'",
                    params![progress.to_string(), crate::store::now(), job, lease]
                )? == 1,
                "job cancelled or lease lost"
            );
            return Ok(json!({"percent":percent}));
        }
        let active: bool = sql.query_row(
            "select exists(select 1 from jobs where id=? and lease=? and state='running')",
            params![job, lease],
            |r| r.get(0),
        )?;
        ensure!(active, "job cancelled or lease lost");
        service.call(op, arg)
    });
    run(db, s, &request, invoke, Some((revision, &job_id, &ticket)))
}

// Psychoscript offloads long compute stretches when polled as a future.
// Dropping it on lease loss interrupts loops even when they never call out.
pub(super) fn drive(
    db: &Db,
    job: &str,
    lease: &str,
    program: psychoscript::Program,
) -> Result<psychoscript::Outcome> {
    use std::{
        future::Future,
        task::{Context as PollContext, Poll, Wake, Waker},
        thread,
        time::Duration,
    };
    struct Notify(thread::Thread);
    impl Wake for Notify {
        fn wake(self: Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Waker::from(Arc::new(Notify(thread::current())));
    let mut ctx = PollContext::from_waker(&waker);
    let mut run = std::pin::pin!(program.run_async());
    let mut checked = Instant::now();
    loop {
        if let Poll::Ready(out) = run.as_mut().poll(&mut ctx) {
            return out.map_err(|_| anyhow::anyhow!("authoring interrupted"));
        }
        thread::park_timeout(Duration::from_millis(100));
        if checked.elapsed() >= Duration::from_millis(100) {
            let active: bool = db.sql.query_row(
                "select exists(select 1 from jobs where id=? and lease=? and state='running')",
                params![job, lease],
                |r| r.get(0),
            )?;
            ensure!(active, "job cancelled or lease lost");
            checked = Instant::now();
        }
    }
}

/// A script that makes too much reads which of its own settings raises the limit.
#[cfg(test)]
#[test]
fn a_full_script_names_the_setting_that_helps() {
    for (background, given, count) in [(false, json!({"heapMiB": 1}), 6250), (true, json!({"heapMiB": 1, "maxSteps": 1_000_000}), 6250)] {
        let limits = budget(&given, background).unwrap();
        let made = psychoscript::Runtime::make().limits(limits).execute("const all=[]; while(true) all.push([])");
        let error = made.json().unwrap_err();
        let says = error.message_lossy();
        assert!(says.contains(&count.to_string()) && says.contains("raise heapMiB") && !says.contains("Limits::"), "{}: {says}", error.kind);
    }
}
