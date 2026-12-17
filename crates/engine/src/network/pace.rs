//! A host can grant a local HTTP listener a bounded interval of paced ticks.
//! Wall time decides when to run the next batch. Only the resulting fixed-step
//! advances and inputs enter the replay. Never infer elapsed simulation time
//! from delayed requests or skipped browser frames.
use super::*;
use journal::Network;
use rusqlite::{Connection, OptionalExtension, params};
use std::time::{Duration, Instant};

const QUANTUM: u32 = 3;
const IDLE: Duration = Duration::from_millis(100);

pub(super) fn register(db: &Connection, room: &str, result: &Value) -> Result<()> {
    db.execute_batch(
    "create table if not exists network_listeners(
       id text primary key, room text not null references network_rooms(id), expires integer not null);
     create table if not exists network_clocks(
       room text primary key references network_rooms(id), id text not null, listener text not null,
       first integer not null, target integer not null, tick integer not null,
       state text not null, expires integer not null, reason text, lag integer not null);")?;
    db.execute(
        "delete from network_listeners where expires<=?",
        [store::now()],
    )?;
    db.execute(
        "insert into network_listeners values(?,?,?)",
        params![
            result.text("listener")?,
            room,
            result["expiresAt"]
                .as_i64()
                .context("missing listener expiry")?
        ],
    )?;
    Ok(())
}

fn installed(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "select exists(select 1 from sqlite_master where name='network_clocks' and type='table')",
        [],
        |r| r.get(0),
    )?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Clock {
    id: String,
    listener: String,
    start_tick: u32,
    target_tick: u32,
    tick: u32,
    state: String,
    expires_at: i64,
    reason: Option<String>,
    max_lag_ticks: u32,
    tick_rate: u32,
}
impl Clock {
    fn read(db: &Connection, room: &str) -> Result<Option<Self>> {
        if !installed(db)? {
            return Ok(None);
        }
        let mut clock=db.query_row(
          "select id,listener,first,target,tick,state,expires,reason,lag from network_clocks where room=?",
          [room],|r|Ok(Self{id:r.get(0)?,listener:r.get(1)?,start_tick:r.get(2)?,target_tick:r.get(3)?,
             tick:r.get(4)?,state:r.get(5)?,expires_at:r.get(6)?,reason:r.get(7)?,max_lag_ticks:r.get(8)?,tick_rate:world::HZ as u32})
        ).optional()?;
        if let Some(v) = clock.as_mut()
            && v.active()
            && v.expires_at <= store::now()
        {
            v.state = "expired".into()
        }
        Ok(clock)
    }
    fn active(&self) -> bool {
        matches!(self.state.as_str(), "queued" | "running")
    }
}
pub(super) fn status(db: &Connection, room: &str) -> Result<Value> {
    Ok(json!(Clock::read(db, room)?))
}
pub(super) fn play(db: &Connection, n: &Network, a: &Value) -> Result<Value> {
    let ticks = a.int("ticks", 0)?;
    ensure!(
        (1..=3600).contains(&ticks),
        "play for 1 to 3600 fixed simulation ticks"
    );
    let start = n.room.tick();
    let target = start + ticks;
    ensure!(
        !n.room.closed
            && n.room.server.run.state.result.is_none()
            && target <= n.room.server.run.state.limit,
        "paced interval exceeds the remaining game"
    );
    let listener = a.text("listener")?;
    ensure!(installed(db)?, "start a local listener first");
    let expires: i64 = db
        .query_row(
            "select expires from network_listeners where id=? and room=?",
            params![listener, n.id],
            |r| r.get(0),
        )
        .optional()?
        .context("unknown listener for this network")?;
    ensure!(
        expires - store::now() >= i64::from(ticks.div_ceil(world::HZ as u32)) + 2,
        "listener expires too early for the requested interval"
    );
    ensure!(
        !Clock::read(db, &n.id)?.is_some_and(|x| x.active()),
        "pause the current clock first"
    );
    let current: u32 = db.query_row(
        "select version from network_rooms where id=? and closed=0",
        [&n.id],
        |r| r.get(0),
    )?;
    ensure!(
        current == n.version && a.get("version").is_none_or(|v| v == current),
        "stale network version, inspect before retrying"
    );
    let clock = store::token(db, "clock")?;
    db.execute(
        "insert or replace into network_clocks values(?,?,?,?,?,?,'queued',?,null,0)",
        params![n.id, clock, listener, start, target, start, expires],
    )?;
    Ok(status(db, &n.id)?)
}
/// Stop before reconstructing a long history. This operation is serialized
/// with the very same transaction that commits each accepted tick batch.
pub(super) fn pause(db: &Connection, s: &Session, a: &Value) -> Result<Value> {
    let id = a.text("network")?;
    let version: Option<u32> = db
        .query_row(
            "select version from network_rooms where id=? and session=? and closed=0",
            params![id, s.id],
            |r| r.get(0),
        )
        .optional()?;
    let version = version.context("unknown network, wrong session or closed room")?;
    ensure!(
        a.get("version").is_none_or(|v| v == version),
        "stale network version, inspect before retrying"
    );
    if let Some(c) = Clock::read(db, id)?
        && c.active()
    {
        ensure!(a.get("clock").is_none_or(|v| v == &c.id), "stale clock");
        db.execute(
            "update network_clocks set state='paused' where room=? and id=?",
            params![id, c.id],
        )?;
    }
    Ok(status(db, id)?)
}

/// The caller cannot supply a clock ID through an ordinary advance. A pulse
/// that lost its lease races safely with an explicit pause or reschedule.
pub(super) fn authorize(
    db: &Connection,
    id: &str,
    pulse: Option<&Pulse>,
    tick: u32,
    ended: bool,
) -> Result<()> {
    let c = Clock::read(db, id)?.filter(Clock::active);
    match (c, pulse) {
        (None, None) => Ok(()),
        (Some(_), None) => {
            bail!("network clock is active, use network.pause before manual stepping")
        }
        (None, Some(_)) => bail!("network clock stopped"),
        (Some(c), Some(p)) => {
            ensure!(
                c.id == p.id && c.tick == p.from && tick > c.tick && tick <= c.target_tick,
                "stale clock pulse"
            );
            let state = if ended || tick == c.target_tick {
                "finished"
            } else {
                "running"
            };
            db.execute(
                "update network_clocks set state=?,tick=?,lag=max(lag,?) where room=? and id=?",
                params![state, tick, p.lag, id, c.id],
            )?;
            Ok(())
        }
    }
}

pub(super) struct Pulse<'a> {
    pub id: &'a str,
    pub from: u32,
    pub count: u32,
    pub settle: bool,
    pub lag: u32,
}
pub(super) struct Pacer {
    listener: String,
    start: Option<(String, Instant)>,
}
impl Pacer {
    pub fn new(listener: &str) -> Self {
        Self {
            listener: listener.into(),
            start: None,
        }
    }
    pub fn poll(&mut self, db: &Db, s: &Session, n: &mut Network) -> Result<Duration> {
        let Some(c) =
            Clock::read(&db.sql, &n.id)?.filter(|c| c.active() && c.listener == self.listener)
        else {
            self.start = None;
            return Ok(IDLE);
        };
        if self.start.as_ref().is_none_or(|(id, _)| id != &c.id) {
            self.start = Some((c.id.clone(), Instant::now()));
        }
        let elapsed = self.start.as_ref().unwrap().1.elapsed();
        let hz = u128::from(c.tick_rate);
        let ideal = c.start_tick + (elapsed.as_nanos() * hz / 1_000_000_000) as u32;
        let until = c.target_tick - c.tick;
        let due = ideal.saturating_sub(c.tick);
        let threshold = QUANTUM.min(until);
        if due < threshold {
            let deadline = Duration::from_nanos(
                ((u128::from(c.tick + threshold - c.start_tick) * 1_000_000_000).div_ceil(hz))
                    as u64,
            );
            return Ok(deadline.saturating_sub(elapsed).min(IDLE));
        }
        let count = if due >= until && until <= QUANTUM * 2 {
            until
        } else {
            (due / QUANTUM).min(2) * QUANTUM
        };
        let pulse = Pulse {
            id: &c.id,
            from: c.tick,
            count,
            settle: count == until,
            lag: due.saturating_sub(QUANTUM),
        };
        let version = n.version;
        if let Err(e) = n.pulse(db, s, &pulse) {
            *n = Network::load(db, s, &n.id)?;
            if version == n.version {
                let reason = e.to_string();
                db.sql.execute("update network_clocks set state='failed',reason=? where room=? and id=? and state in ('queued','running')",
                   params![reason,n.id,c.id])?;
            }
        }
        // Leave a turn for queued proposals between catch-up batches.
        Ok(Duration::ZERO)
    }
}
