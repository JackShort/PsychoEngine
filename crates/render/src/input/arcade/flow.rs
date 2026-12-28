//! The original single-seat shell has one navigation owner per input surface.
//! No recording bytes, device handles or presentation callbacks live here.
use super::{number, text};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct ArcadeFlow {
    phase: &'static str,
    ready: bool,
    recovering: bool,
    run: u64,
    serial: u64,
    menu_reset: String,
    opening: Option<Opening>,
    replay: Option<Replay>,
}
struct Opening {
    id: String,
    saved: bool,
    imported: bool,
    watching: bool,
    end: f64,
    previous: &'static str,
    shown: Option<f64>,
    cancelled: bool,
}
struct Replay {
    end: f64,
    desired: f64,
    paused: bool,
    seek: Option<String>,
    deferred: bool,
}

pub(super) fn heading(saved: bool, watching: bool) -> &'static str {
    if !saved {
        "Starting"
    } else if watching {
        "Opening replay"
    } else {
        "Restoring game"
    }
}
pub(super) fn can_leave(pointer: bool, since: f64) -> bool {
    !pointer || since >= 400.
}
pub(super) fn restart(from: &str) -> bool {
    matches!(from, "paused" | "replay" | "result")
}
pub(super) fn target(tick: f64, end: f64) -> f64 {
    tick.round().max(0.).min(end)
}
pub(super) fn time(tick: f64, end: f64) -> Value {
    json!({"elapsed":(tick/60.).floor(),"duration":(end/60.).floor(),"done":tick>=end})
}
pub(super) fn playback(paused: bool) -> Value {
    if paused {
        json!({"icon":"play","label":"Play replay","sound":"paused"})
    } else {
        json!({"icon":"pause","label":"Pause replay","sound":"replay"})
    }
}
impl ArcadeFlow {
    fn id(&mut self, kind: &str) -> String {
        self.serial += 1;
        format!("{kind}-{}", self.serial)
    }
    fn waiting(&self) -> bool {
        self.opening.as_ref().is_some_and(|v| !v.cancelled)
    }
    fn seeking(&self) -> bool {
        self.replay.as_ref().is_some_and(|v| v.seek.is_some())
    }
    fn state(&self) -> Value {
        let replay = self
            .replay
            .as_ref()
            .map(|r| json!({"end":r.end,"desired":r.desired,"paused":r.paused,"seek":r.seek}));
        let active = self.ready
            && (self.phase == "playing"
                || self.phase == "replay" && self.replay.as_ref().is_some_and(|r| !r.paused));
        json!({"ready":self.ready,"run":self.run,"active":active,"opening":self.waiting(),
            "busy":self.waiting()||self.seeking(),"replay":replay})
    }
    fn present(&mut self, phase: &'static str, out: &mut Value) {
        self.phase = phase;
        if self.recovering {
            return;
        }
        out["phase"] = json!(phase);
        match phase {
            "menu" => {
                out["screen"] = json!("menu");
                out["foreign"] = json!(true);
            }
            "paused" => out["screen"] = json!("pause"),
            "result" => {
                out["screen"] = json!("result");
                out["save"] = json!("last");
            }
            "playing" => {
                out["activate"] = json!(true);
                out["update"] = json!(true);
            }
            _ => {}
        }
    }
    fn menu(&mut self, out: &mut Value) {
        if self.opening.take().is_some_and(|o| o.saved && !o.cancelled) {
            out["leave"] = json!(true);
        }
        if restart(self.phase) {
            self.run += 1;
            self.menu_reset = self.id("menu");
            out["reset"] = json!(self.menu_reset);
        }
        self.replay = None;
        out["cut"] = json!(true);
        self.present("menu", out);
    }
    fn pause(&mut self, tick: f64, out: &mut Value) {
        self.present("paused", out);
        if tick > 0. && !self.recovering {
            out["save"] = json!("auto");
        }
    }
    fn enter(&mut self, held: bool, q: &Value, out: &mut Value) {
        out["neutral"] = json!(held);
        out["sync"] = json!(true);
        if q["ended"] == true {
            self.present("result", out);
        } else if q["hidden"] == true {
            self.pause(number(&q["observed"]), out);
        } else {
            self.present("playing", out);
        }
    }
    fn playback(&mut self, paused: bool, out: &mut Value) {
        if let Some(r) = self.replay.as_mut() {
            r.paused = paused;
            if !self.recovering {
                out["playback"] = playback(paused);
            }
        }
    }
    fn time(&mut self, tick: f64, out: &mut Value) {
        if let Some(r) = self.replay.as_ref() {
            out["time"] = time(tick, r.end);
            if tick >= r.end && !r.paused {
                self.playback(true, out);
            }
        }
    }
    // Slider changes replace the destination, never the in-flight seek.
    fn seek(&mut self, destination: f64, out: &mut Value) {
        let Some(r) = self.replay.as_mut() else {
            return;
        };
        r.desired = target(destination, r.end);
        r.deferred = self.recovering;
        if r.seek.is_some() || r.deferred {
            return;
        }
        self.serial += 1;
        r.seek = Some(format!("seek-{}", self.serial));
        out["seek"] = json!({"id":r.seek,"tick":r.desired});
    }
    fn opened(&mut self, opening: Opening, q: &Value, out: &mut Value) {
        if opening.saved {
            out["resume"] = json!(opening.imported);
        }
        out["begun"] = json!(true);
        out["opened"] = json!(true);
        out["cut"] = json!(true);
        self.run += 1;
        if opening.watching {
            self.replay = Some(Replay {
                end: opening.end,
                desired: 0.,
                paused: false,
                seek: None,
                deferred: false,
            });
            self.present("replay", out);
            self.playback(false, out);
            self.seek(0., out);
        } else {
            self.replay = None;
            self.enter(opening.saved, q, out);
        }
    }
    fn invalid(&mut self, id: &str, reason: &str, tick: f64, out: &mut Value) -> bool {
        let mut other = false;
        let mut previous = "menu";
        if let Some(o) = self.opening.as_ref().filter(|o| o.id == id && !o.cancelled) {
            previous = o.previous;
            if o.saved {
                other = reason.contains("other_version");
                out["invalid"] = json!(if other { "foreign" } else { "record" });
            }
            self.opening = None;
        } else if !id.is_empty() && id == self.menu_reset {
            self.menu_reset.clear();
        } else if !self
            .replay
            .as_ref()
            .is_some_and(|r| r.seek.as_deref() == Some(id))
        {
            return false;
        }
        out["failed"] = json!(true);
        if other {
            out["notice"] = json!(
                "This save is from another version of the game and does not fit this one. It stays stored."
            );
            out["duration"] = json!(8000);
        } else {
            out["notice"] = json!(format!("This recording could not be restored. {reason}"));
            out["duration"] = json!(4400);
        }
        if previous == "paused" {
            self.pause(tick, out);
        } else {
            self.menu(out);
        }
        true
    }
    pub(super) fn request(&mut self, q: &Value) -> Value {
        let mut response = json!({});
        let out = &mut response;
        let tick = number(&q["tick"]);
        let event = text(&q["event"]);
        let id = text(&q["id"]);
        match event {
            "boot" => {
                *self = Self {
                    phase: "loading",
                    serial: self.serial,
                    ..Self::default()
                }
            }
            "failure" => {
                self.ready = false;
                self.recovering = false;
                self.opening = None;
                self.replay = None;
                out["dropFrame"] = json!(true);
                self.present("failure", out);
            }
            _ if self.phase == "failure" => return Value::Null,
            "ready" if self.phase == "loading" && !self.recovering => self.ready = true,
            "menu" if self.ready => self.menu(out),
            // A late click may outlive the cover that produced it.
            "start"
                if self.ready
                    && matches!(self.phase, "menu" | "paused" | "result")
                    && !self.waiting() =>
            {
                let saved = q["saved"] == true;
                let watching = saved && q["watch"] == true;
                let id = self.id("open");
                self.menu_reset.clear();
                self.opening = Some(Opening {
                    id: id.clone(),
                    saved,
                    watching,
                    imported: q["slot"] == "imported",
                    end: number(&q["ticks"]).max(0.),
                    previous: self.phase,
                    shown: None,
                    cancelled: false,
                });
                self.present("starting", out);
                out["heading"] = json!(heading(saved, watching));
                out["gesture"] = json!(!watching);
                out[if saved { "restore" } else { "reset" }] = json!(id);
            }
            "opening" if self.ready && self.waiting() => {
                let opening = self.opening.as_mut().unwrap();
                if !opening.saved || opening.id != id {
                    return Value::Null;
                }
                if opening.shown.is_none() {
                    opening.shown = Some(number(&q["now"]));
                    out["reveal"] = json!(true);
                }
                out["progress"] =
                    json!((number(&q["done"]) / number(&q["ticks"]).max(1.)).clamp(0., 1.));
            }
            "cancel" if self.ready && self.waiting() => {
                let opening = self.opening.as_mut().unwrap();
                let since = opening.shown.map_or(0., |at| number(&q["now"]) - at);
                if !opening.saved || !can_leave(q["pointer"] == true, since) {
                    return Value::Null;
                }
                // Keep the token until another operation supersedes it. A restore
                // may already have committed just before the worker saw leave.
                opening.cancelled = true;
                out["leave"] = json!(true);
                if opening.previous == "paused" {
                    self.pause(tick, out);
                } else {
                    out["cut"] = json!(true);
                    self.present("menu", out);
                }
            }
            "reset" if !id.is_empty() && id == self.menu_reset => {
                self.menu_reset.clear();
                out["begun"] = json!(true);
            }
            "restored" | "reset"
                if self
                    .opening
                    .as_ref()
                    .is_some_and(|o| o.id == id && o.saved == (event == "restored")) =>
            {
                let op = self.opening.take().unwrap();
                self.opened(op, q, out);
            }
            "invalid" if self.invalid(id, text(&q["reason"]), tick, out) => {}
            "enter" if self.ready && self.phase == "paused" => {
                self.run += 1;
                out["gesture"] = json!(true);
                self.enter(true, q, out);
            }
            "pause" if self.ready && self.phase == "playing" => self.pause(tick, out),
            "result" if self.phase == "playing" => self.present("result", out),
            "pause" if self.ready && self.phase == "replay" => self.playback(true, out),
            "scrub" if self.ready && self.phase == "replay" => {
                self.playback(true, out);
                self.seek(number(&q["target"]), out);
            }
            "toggle" if self.ready && self.phase == "replay" => {
                let Some(r) = self.replay.as_ref() else {
                    return Value::Null;
                };
                let paused = r.paused;
                if tick >= r.end {
                    self.seek(0., out);
                }
                self.playback(!paused, out);
            }
            "time" if self.ready && self.phase == "replay" && !self.seeking() => {
                self.time(tick, out)
            }
            "seeked"
                if self
                    .replay
                    .as_ref()
                    .is_some_and(|r| r.seek.as_deref() == Some(id)) =>
            {
                let r = self.replay.as_mut().unwrap();
                r.seek = None;
                let desired = r.desired;
                let observed = number(&q["observed"]);
                if desired != observed {
                    self.seek(desired, out);
                } else {
                    self.run += 1;
                    out["sync"] = json!(true);
                    out["cut"] = json!(true);
                    out["update"] = json!(true);
                    out["resetDisplay"] = json!(true);
                    out["sound"] = json!(if r.paused { "paused" } else { "replay" });
                    self.time(observed, out);
                }
            }
            "suspend" if !self.recovering => {
                self.ready = false;
                self.recovering = true;
                out["dropFrame"] = json!(true);
                out["phase"] = json!("recovering");
                let changing = q["changing"] == true;
                out["lost"] = json!(!changing);
                out["graphics"] = json!(if changing {
                    "Updating graphics"
                } else {
                    "Restoring graphics"
                });
            }
            "recover" if self.recovering => {
                self.ready = true;
                self.recovering = false;
                out["cut"] = json!(true);
                match self.phase {
                    "playing" | "paused" => self.pause(tick, out),
                    "replay" => {
                        self.present("replay", out);
                        self.playback(true, out);
                        if let Some(r) = self.replay.as_ref().filter(|r| r.deferred) {
                            self.seek(r.desired, out);
                        }
                    }
                    "result" => self.present("result", out),
                    "starting" if self.waiting() => {
                        self.present("starting", out);
                        let op = self.opening.as_mut().unwrap();
                        op.shown = None;
                        out["heading"] = json!(heading(op.saved, op.watching));
                    }
                    _ => self.menu(out),
                }
            }
            _ => return Value::Null,
        }
        out["state"] = self.state();
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn menu() -> ArcadeFlow {
        let mut c = ArcadeFlow::default();
        for event in ["boot", "ready", "menu"] {
            c.request(&json!({"event":event}));
        }
        c
    }
    #[test]
    fn opening_cancel_can_race_commit_but_superseded_replies_are_ignored() {
        let mut c = menu();
        let open = json!({"event":"start","saved":true,"slot":"imported"});
        let a = c.request(&open)["restore"].clone();
        assert!(
            c.request(&json!({"event":"cancel","pointer":true,"now":5000}))
                .is_null()
        );
        let show = c.request(&json!({"event":"opening","id":a,"now":5100,"done":1,"ticks":2}));
        assert_eq!(show["progress"], 0.5);
        assert!(
            c.request(&json!({"event":"cancel","pointer":true,"now":5499}))
                .is_null()
        );
        assert_eq!(
            c.request(&json!({"event":"cancel","pointer":true,"now":5500}))["leave"],
            true
        );
        let b = c.request(&open)["restore"].clone();
        for event in ["invalid", "restored", "opening"] {
            assert!(c.request(&json!({"event":event,"id":a})).is_null());
        }
        assert_eq!(c.request(&json!({"event":"cancel"}))["leave"], true);
        let opened = c.request(&json!({"event":"restored","id":b}));
        assert_eq!(opened["resume"], true);
        assert_eq!(opened["phase"], "playing");
        assert!(c.request(&json!({"event":"restored","id":b})).is_null());
    }
    #[test]
    fn only_final_seek_commits_and_recovery_does_not_rewind_playback() {
        let mut c = menu();
        let id =
            c.request(&json!({"event":"start","saved":true,"watch":true,"ticks":120}))["restore"]
                .clone();
        let first = c.request(&json!({"event":"restored","id":id}))["seek"]["id"].clone();
        for target in [47, 60] {
            assert!(c.request(&json!({"event":"scrub","target":target}))["seek"].is_null());
        }
        let next = c.request(&json!({"event":"seeked","id":first,"observed":0}));
        assert_eq!(next["seek"]["tick"], 60.);
        let seeked = c.request(&json!({"event":"seeked","id":next["seek"]["id"],"observed":60}));
        assert_eq!(seeked["time"]["elapsed"], 1.);
        assert!(c.request(&json!({"event":"start"})).is_null());
        c.request(&json!({"event":"toggle","tick":60}));
        c.request(&json!({"event":"suspend","tick":84}));
        let recovered = c.request(&json!({"event":"recover","tick":84}));
        assert_eq!(recovered["state"]["replay"]["paused"], true);
        assert!(recovered["seek"].is_null());
    }
}
