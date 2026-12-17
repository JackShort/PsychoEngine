//! Vegetation simulation-v2 guest. All durable data is in the declared state
//! and typed Plot fields. No renderer, scatter algorithm or asset dependencies.
#![no_std]
mod ecology;
mod traits;
use traits::{CAP, Species, Traits};
#[path = "sdk/mod.rs"]
mod psy;
use ecology::*;
use psy::{Surface, Weather, frame, get, key, param, result, set};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const PLOT: u32 = key("Plot");
#[repr(C)]
struct State {
    climate: Climate,
    day: u32,
    year: u32,
    interval: u32,
    days: u32,
    last: u32,
    steps: u32,
    count: u32,
    dirty: u32,
    losses: u32,
    recruits: u32,
    edits: u32,
    tick: u32,
    plants: [Plant; MAX],
    book: Species,
    retired: [[u32; 3]; MAX],
    retired_count: u32,
    elapsed: u32,
    visits: u32,
    deferred: u32,
    world_seed: u32,
    epoch: u32,
    dormant: [Plant; MAX],
    dormant_count: u32,
}
const _: [(); 28696] = [(); core::mem::size_of::<State>()];
static mut STATE: State = State {
    climate: Climate::DEFAULT,
    day: 145,
    year: 0,
    interval: 30,
    days: 7,
    last: 0,
    steps: 0,
    count: 0,
    dirty: 1,
    losses: 0,
    recruits: 0,
    edits: 0,
    tick: 0,
    plants: [Plant::EMPTY; MAX],
    book: [Traits::EMPTY; CAP],
    retired: [[0; 3]; MAX],
    retired_count: 0,
    elapsed: 0,
    visits: 0,
    deferred: 0,
    world_seed: 0,
    epoch: 0,
    dormant: [Plant::EMPTY; MAX],
    dormant_count: 0,
};
#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut STATE) as usize
}

fn read_plot(id: u32) -> Input {
    let mut data = Input::default();
    get(id, PLOT, key("guild"), &mut data.guild);
    get(id, PLOT, key("profile"), &mut data.profile);
    get(id, PLOT, key("stable"), &mut data.stable);
    get(id, PLOT, key("patch"), &mut data.patch);
    get(id, PLOT, key("initial"), &mut data.initial);
    get(id, PLOT, key("exposure"), &mut data.exposure);
    get(id, PLOT, key("fertility"), &mut data.fertility);
    get(id, PLOT, key("irrigation"), &mut data.irrigation);
    data
}
fn write_plot(p: &Plant, day: u32, book: &Species) {
    let id = p.id;
    set(id, PLOT, key("species"), &p.public_species(book));
    set(id, PLOT, key("ageDays"), &p.age);
    set(id, PLOT, key("flowering"), &p.flowering);
    set(id, PLOT, key("removed"), &u32::from(p.removed != 0));
    set(id, PLOT, key("biome"), &p.biome);
    set(id, PLOT, key("size"), &p.size);
    set(id, PLOT, key("leaves"), &p.leaves);
    let tint = if let Some(t) = p.traits(book) {
        t.tint(p, day)
    } else {
        pigment(p, day)
    };
    set(id, PLOT, key("tint"), &tint);
    set(id, PLOT, key("water"), &p.water);
    set(id, PLOT, key("light"), &p.light);
    set(id, PLOT, key("health"), &p.health);
}
impl State {
    fn pulse(&mut self, now: u32) -> i32 {
        self.tick = now;
        // Weather edits refresh outputs without postponing the next scheduled
        // growth pulse. A calendar edit deliberately establishes a new epoch.
        let reset = self.steps == 0 || self.dirty == 2;
        let due = !reset && self.days > 0 && now.saturating_sub(self.last) >= self.interval;
        // A paused calendar still needs to notice a change of membership.
        let mut ids = [0u32; MAX + 1];
        let n = psy::members(PLOT, 0, &mut ids);
        if n > MAX {
            return 21;
        }
        if self.dirty == 0
            && !due
            && n == self.count as usize
            && (0..n).all(|i| ids[i] == self.plants[i].id)
        {
            return 0;
        }
        let days = if due { self.days } else { 0 };
        self.dirty = 0;
        if due || reset {
            self.last = now;
        }
        self.steps = self.steps.saturating_add(1);
        let mut positions = [[0.; 3]; MAX];
        let mut xz = [[0.; 2]; MAX];
        let mut input = [Input::default(); MAX];
        let mut claimed = [0u32; 256];
        for i in 0..n {
            let Some(p) = psy::pose(ids[i]) else {
                return 22;
            };
            xz[i] = [p.translation[0], p.translation[2]];
            positions[i] = p.translation;
            input[i] = read_plot(ids[i]);
            if input[i].profile != 0 {
                let t = &self.book[input[i].profile as usize - 1];
                if t.species == 0 {
                    return 23;
                }
                input[i].guild = t.guild;
            }
            if input[i].stable == 0 {
                input[i].stable = ids[i];
            }
            let stable = input[i].stable;
            let mut bucket = (variation(19, stable) * 256.) as usize;
            while claimed[bucket] != 0 {
                if claimed[bucket] == stable {
                    return 24;
                }
                bucket = (bucket + 1) & 255;
            }
            claimed[bucket] = stable;
        }
        let mut land = [Surface::default(); MAX];
        let mut air = [Weather::default(); MAX];
        if n > 0 {
            psy::surface(&xz[..n], &mut land[..n]);
            psy::weather(&positions[..n], &mut air[..n]);
        }
        let seed = psy::seed();
        self.world_seed = seed;
        // Match active and dormant rows by stable specimen identity. Only
        // build the lookup for a change of roster. Keep the common path
        // linear even if a complete colony swaps cells in one fixed tick.
        let old = self.count as usize;
        let sleep = self.dormant_count as usize;
        let mut next = [Plant::EMPTY; MAX];
        let changed = old != n || (0..n).any(|i| self.plants[i].stable != input[i].stable);
        let mut seen = [false; MAX * 2];
        let mut index = [u16::MAX; MAX * 4];
        let home = |stable: u32| (stable.wrapping_mul(0x9e3779b9) >> 23) as usize;
        let read = |i: usize| {
            if i < MAX {
                &self.plants[i]
            } else {
                &self.dormant[i - MAX]
            }
        };
        if changed {
            for i in (0..old).chain(MAX..MAX + sleep) {
                let mut j = home(read(i).stable);
                while index[j] != u16::MAX {
                    j = (j + 1) & (MAX * 4 - 1)
                }
                index[j] = i as u16;
            }
        }
        for i in 0..n {
            let id = ids[i];
            let stable = input[i].stable;
            let existing = if !changed {
                Some(&self.plants[i])
            } else {
                let mut j = home(stable);
                loop {
                    if index[j] == u16::MAX {
                        break None;
                    }
                    let slot = index[j] as usize;
                    let p = read(slot);
                    if p.stable == stable {
                        seen[slot] = true;
                        break Some(p);
                    }
                    j = (j + 1) & (MAX * 4 - 1)
                }
            };
            let mut p = match existing {
                Some(p) => *p,
                None => establish(
                    stable,
                    seed,
                    input[i],
                    habitat(&land[i], &air[i], &self.climate, self.day),
                ),
            };
            if existing.is_none() {
                if let Some(t) = p.traits(&self.book) {
                    if p.species != 0 {
                        p.age = (input[i].initial * t.days as f32) as u32;
                        p.size = t.size(p.age);
                    }
                }
                if let Some(row) = self.retired[..self.retired_count as usize]
                    .iter()
                    .find(|row| row[0] == stable)
                {
                    p.lose(1.);
                    p.removed = row[1];
                    p.seed = [0.; 4];
                }
            }
            p.id = id;
            [p.x, p.z] = xz[i];
            next[i] = p;
        }
        if changed {
            // A retired record already has a durable event ID. All other
            // plots keep their complete propagule bank and soil history
            // without advancing while unloaded. Never silently evict one.
            let mut count = 0;
            for i in 0..sleep {
                if !seen[MAX + i] {
                    self.dormant[count] = self.dormant[i];
                    count += 1;
                }
            }
            for i in 0..old {
                if !seen[i] && self.plants[i].removed == 0 {
                    if count == MAX {
                        return 25;
                    }
                    let mut saved = self.plants[i];
                    saved.id = 0;
                    self.dormant[count] = saved;
                    count += 1;
                }
            }
            for i in count..sleep {
                self.dormant[i] = Plant::EMPTY;
            }
            self.dormant_count = count as u32;
        }
        self.plants = next;
        self.count = n as u32;
        let mut remaining = days;
        loop {
            let dt = remaining.min(7);
            self.day += dt;
            if self.day >= 365 {
                self.day -= 365;
                self.year = self.year.saturating_add(1);
            }
            let mut context = [Neighbours::default(); MAX];
            (self.visits, self.deferred) = interact(
                &self.plants[..n],
                &mut context[..n],
                &self.climate.wind,
                &self.book,
                self.epoch,
            );
            if dt != 0 {
                self.epoch = self.epoch.wrapping_add(1)
            }
            self.elapsed = self.elapsed.saturating_add(dt);
            for i in 0..n {
                let p = &mut self.plants[i];
                let previous = p.species;
                let h = habitat(&land[i], &air[i], &self.climate, self.day);
                grow(p, h, input[i], context[i], self.day, dt, &self.book);
                if previous != 0 && p.species == 0 {
                    self.losses = self.losses.saturating_add(1);
                }
                if previous == 0 && p.species != 0 {
                    self.recruits = self.recruits.saturating_add(1);
                }
            }
            remaining -= dt;
            if remaining == 0 {
                break;
            }
        }
        for p in &self.plants[..n] {
            write_plot(p, self.day, &self.book);
        }
        0
    }
    fn define(&mut self) {
        let mut slot = 0u32;
        param(key("slot"), &mut slot);
        let index = slot as usize - 1;
        let mut accepted = false;
        if let Some(t) = Traits::read() {
            let current = self.book[index];
            let unique = !self
                .book
                .iter()
                .enumerate()
                .any(|(i, q)| i != index && q.species == t.species);
            if unique
                && (current.species == 0
                    || (current.species == t.species && current.guild == t.guild))
            {
                self.book[index] = t;
                self.dirty = self.dirty.max(1);
                accepted = true;
            }
        }
        result(key("accepted"), &u32::from(accepted));
        result(key("effectiveTick"), &self.tick.saturating_add(1));
    }
    fn remove(&mut self) {
        let (mut id, mut event) = (0u32, 0u32);
        param(key("plot"), &mut id);
        param(key("event"), &mut event);
        let mut ok = false;
        let mut stamp = self.tick.saturating_add(1);
        let mut stable = 0u32;
        if let Some(plant) = self.plants[..self.count as usize]
            .iter_mut()
            .find(|p| p.id == id)
        {
            stable = plant.stable;
            if let Some(t) = self.retired[..self.retired_count as usize]
                .iter()
                .find(|row| row[0] == stable || row[1] == event)
            {
                ok = t[0] == stable && t[1] == event;
                stamp = t[2];
            } else if self.retired_count < MAX as u32 {
                self.retired[self.retired_count as usize] = [stable, event, stamp];
                self.retired_count += 1;
                if plant.species != 0 {
                    self.losses = self.losses.saturating_add(1)
                }
                plant.lose(1.);
                plant.removed = event;
                plant.seed = [0.; 4];
                self.dirty = self.dirty.max(1);
                self.edits = self.edits.saturating_add(1);
                ok = true;
            }
        }
        result(key("accepted"), &u32::from(ok));
        result(key("stable"), &stable);
        result(key("effectiveTick"), &stamp);
        result(key("event"), &event);
    }
    fn progress(&self) {
        let paused = self.days == 0;
        let next = if paused {
            0
        } else {
            self.last.saturating_add(self.interval)
        };
        result(key("tick"), &self.tick);
        result(key("seed"), &self.world_seed);
        result(key("elapsedDays"), &self.elapsed);
        result(key("interval"), &self.interval);
        result(key("days"), &self.days);
        result(key("paused"), &u32::from(paused));
        result(key("nextUpdate"), &next);
        result(key("visits"), &self.visits);
        result(key("deferred"), &self.deferred);
        result(key("visitLimit"), &(VISITS as u32));
        result(key("plotLimit"), &(MAX as u32));
        result(key("speciesLimit"), &(CAP as u32));
        result(
            key("profiles"),
            &(self.book.iter().filter(|t| t.species != 0).count() as u32),
        );
        result(key("removed"), &self.retired_count);
        result(key("dormant"), &self.dormant_count);
        result(key("dormantLimit"), &(MAX as u32));
    }
    fn page(&self) {
        // Reserve one bounded query instead of an SDK read per plot. Empty
        // tail slots carry null entity handles and zeroed fields.
        let mut offset = 0u32;
        param(key("offset"), &mut offset);
        let mut ids = [0u32; 32];
        let mut stable = [0u32; 32];
        let mut species = [0u32; 32];
        let mut removed = [0u32; 32];
        let mut tint = [[0f32; 3]; 32];
        let mut age = [0u32; 32];
        let mut size = [0f32; 32];
        let mut leaves = [0f32; 32];
        let mut flowering = [0f32; 32];
        let mut health = [0f32; 32];
        let start = self.count.min(offset);
        let end = self.count.min(start + 32);
        for (i, p) in self.plants[start as usize..end as usize].iter().enumerate() {
            ids[i] = p.id;
            stable[i] = p.stable;
            species[i] = p.public_species(&self.book);
            removed[i] = u32::from(p.removed != 0);
            age[i] = p.age;
            size[i] = p.size;
            leaves[i] = p.leaves;
            flowering[i] = p.flowering;
            health[i] = p.health;
            tint[i] = if let Some(t) = p.traits(&self.book) {
                t.tint(p, self.day)
            } else {
                pigment(p, self.day)
            };
        }
        result(key("tick"), &self.tick);
        result(key("total"), &self.count);
        result(key("count"), &(end - start));
        result(key("next"), &end);
        result(key("plots"), &ids);
        result(key("stable"), &stable);
        result(key("species"), &species);
        result(key("removed"), &removed);
        result(key("ageDays"), &age);
        result(key("size"), &size);
        result(key("leaves"), &leaves);
        result(key("flowering"), &flowering);
        result(key("health"), &health);
        result(key("tint"), &tint);
    }
    fn phenotype(&self) {
        let mut id = 0u32;
        param(key("plot"), &mut id);
        let p = self.plants[..self.count as usize]
            .iter()
            .find(|p| p.id == id)
            .copied()
            .unwrap_or(Plant::EMPTY);
        let traits = p.traits(&self.book);
        let maturity = traits.map_or(if p.species <= 2 { 3650 } else { 160 }, |t| t.days);
        let next = traits.map_or(
            if self.day < 65 || self.day >= 277 {
                65
            } else {
                277
            },
            |t| t.next_day(self.day),
        );
        result(key("found"), &u32::from(p.id != 0));
        result(key("tick"), &self.tick);
        result(key("stable"), &p.stable);
        result(key("patch"), &p.patch);
        result(key("profile"), &p.profile);
        result(key("guild"), &p.species);
        result(key("species"), &p.public_species(&self.book));
        result(key("ageDays"), &p.age);
        result(key("normalizedAge"), &unit(p.age as f32 / maturity as f32));
        result(key("flowering"), &p.flowering);
        result(key("nextDay"), &next);
        result(key("seedBank"), &p.seed);
        result(key("removed"), &u32::from(p.removed != 0));
        result(key("event"), &p.removed);
    }
    fn configure(&mut self) {
        let c = &mut self.climate;
        param(key("mean"), &mut c.mean);
        param(key("amplitude"), &mut c.amplitude);
        param(key("rain"), &mut c.rain);
        param(key("waterTable"), &mut c.water);
        param(key("solar"), &mut c.solar);
        param(key("weather"), &mut c.coupling);
        self.dirty = self.dirty.max(1);
        result(key("accepted"), &1u32);
    }
    fn airflow(&mut self) {
        let w = &mut self.climate.wind;
        let (mut source, mut enabled) = (0u32, 0u32);
        param(key("enabled"), &mut enabled);
        param(key("sourceTick"), &mut source);
        let ok = enabled == 0 || (source <= self.tick && (w.enabled == 0 || source >= w.source));
        if ok {
            w.received = self.tick.saturating_add(1);
            w.source = source;
            w.enabled = enabled;
            param(key("mean"), &mut w.mean);
            param(key("gust"), &mut w.gust);
            param(key("responseTicks"), &mut w.response);
        }
        result(key("accepted"), &u32::from(ok));
    }
    fn flow(&self) {
        let w = &self.climate.wind;
        result(key("active"), &w.enabled);
        result(key("tick"), &self.tick);
        result(key("receivedTick"), &w.received);
        result(key("sourceTick"), &w.source);
        result(key("responseTicks"), &w.response);
        result(key("ready"), &u32::from(w.enabled != 0));
        result(key("mean"), &w.mean);
        result(key("gust"), &w.gust);
        result(key("requested"), &w.target());
        result(key("wind"), &w.actual);
        result(key("clipped"), &0u32);
    }
    fn calendar(&mut self) {
        param(key("day"), &mut self.day);
        param(key("interval"), &mut self.interval);
        param(key("days"), &mut self.days);
        self.dirty = 2;
        result(key("accepted"), &1u32);
        result(key("effectiveTick"), &self.tick.saturating_add(1));
    }
    fn edit(&mut self, sow: bool) -> i32 {
        let mut center = [0f32; 2];
        let mut radius = 0f32;
        let mut guild = 0u32;
        let mut amount = 0f32;
        param(key("center"), &mut center);
        param(key("radius"), &mut radius);
        param(key("amount"), &mut amount);
        if sow {
            param(key("guild"), &mut guild);
        }
        let mut affected = 0u32;
        let mut stable = [0u32; 16];
        for p in &mut self.plants[..self.count as usize] {
            let dx = center[0] - p.x;
            let dz = center[1] - p.z;
            let falloff = unit(2. - 2. * (dx * dx + dz * dz) / (radius * radius));
            if falloff <= 0. || amount == 0. || p.removed != 0 {
                continue;
            }
            let dose = falloff * amount;
            if sow {
                let k = (guild - 1) as usize;
                p.seed[k] = unit(p.seed[k] + dose);
            } else {
                if p.species == 0 {
                    continue;
                }
                p.lose(dose);
                for x in &mut p.seed {
                    *x *= 1. - 0.5 * dose;
                }
                if p.species == 0 {
                    self.losses = self.losses.saturating_add(1);
                }
            }
            if affected < 16 {
                stable[affected as usize] = p.stable;
            }
            affected += 1;
        }
        self.edits = self.edits.saturating_add(1);
        self.dirty = self.dirty.max(1);
        result(key("affected"), &affected);
        result(key("effectiveTick"), &self.tick.saturating_add(1));
        result(key("ids"), &stable);
        result(key("truncated"), &u32::from(affected > 16));
        0
    }
    fn inspect(&self) {
        let mut entity = 0u32;
        param(key("plot"), &mut entity);
        let p = self.plants[..self.count as usize]
            .iter()
            .find(|p| p.id == entity)
            .copied()
            .unwrap_or(Plant::EMPTY);
        result(key("found"), &((p.id != 0) as u32));
        result(key("age"), &p.age);
        result(key("height"), &p.height(&self.book));
        result(key("radius"), &p.radius(&self.book));
        result(key("competition"), &p.demand);
        result(key("snow"), &p.snow);
        result(key("humus"), &p.humus);
        result(key("seedBank"), &p.seed);
        result(key("recoveryDays"), &p.delay);
        result(key("species"), &p.public_species(&self.book));
        result(key("biome"), &p.biome);
        result(key("water"), &p.water);
        result(key("health"), &p.health);
        result(key("light"), &p.light);
        result(key("size"), &p.size);
        result(key("leaves"), &p.leaves);
    }
    fn status(&self) {
        let mut living = 0u32;
        let mut cover = 0f32;
        let mut water = 0f32;
        for p in &self.plants[..self.count as usize] {
            living += (p.species != 0) as u32;
            cover += p.size * p.leaves;
            water += p.water;
        }
        let den = self.count.max(1) as f32;
        result(key("tick"), &self.tick);
        result(key("day"), &self.day);
        result(key("year"), &self.year);
        result(key("season"), &season(self.day));
        result(key("steps"), &self.steps);
        result(key("plots"), &self.count);
        result(key("living"), &living);
        result(key("losses"), &self.losses);
        result(key("recruits"), &self.recruits);
        result(key("edits"), &self.edits);
        result(key("meanWater"), &(water / den));
        result(key("meanCover"), &(cover / den));
    }
    fn site(&self) {
        let mut xz = [0f32; 2];
        param(key("point"), &mut xz);
        let mut land = [Surface::default()];
        let mut air = [Weather::default()];
        psy::surface(&[xz], &mut land);
        psy::weather(&[[xz[0], land[0].height + 1., xz[1]]], &mut air);
        let h = habitat(&land[0], &air[0], &self.climate, self.day);
        result(key("ground"), &((land[0].ground != 0) as u32));
        result(key("biome"), &h.biome);
        result(key("height"), &h.height);
        result(key("slope"), &h.slope);
        result(key("temperature"), &h.temperature);
        result(key("rain"), &h.rain);
        result(key("sun"), &h.sun);
        result(key("soil"), &h.soil);
        result(key("flood"), &h.flood);
        result(key("scores"), &h.scores);
    }
    fn survey(&self) {
        let mut xz = [[0f32; 2]; 16];
        param(key("points"), &mut xz);
        let mut land = [Surface::default(); 16];
        psy::surface(&xz, &mut land);
        let air = Weather::default();
        let mut biome = [0u32; 16];
        let mut scores = [[0f32; 4]; 16];
        for i in 0..16 {
            let h = habitat(&land[i], &air, &self.climate, self.day);
            biome[i] = h.biome;
            scores[i] = h.scores;
        }
        result(key("biomes"), &biome);
        result(key("scores"), &scores);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // One private store per entry, never re-entered by the host.
    let s = unsafe { &mut *(&raw mut STATE) };
    match token {
        psy::POST_PHYSICS => {
            s.climate.wind.advance();
            return s.pulse(frame().tick);
        }
        x if x == key("species") => s.define(),
        x if x == key("page") => s.page(),
        x if x == key("progress") => s.progress(),
        x if x == key("phenotype") => s.phenotype(),
        x if x == key("remove") => s.remove(),
        x if x == key("airflow") => s.airflow(),
        x if x == key("flow") => s.flow(),
        x if x == key("climate") => s.configure(),
        x if x == key("calendar") => s.calendar(),
        x if x == key("disturb") => return s.edit(false),
        x if x == key("sow") => return s.edit(true),
        x if x == key("site") => s.site(),
        x if x == key("survey") => s.survey(),
        x if x == key("plant") => s.inspect(),
        x if x == key("status") => s.status(),
        _ => return 20,
    }
    0
}
