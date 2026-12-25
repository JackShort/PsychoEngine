//! A run that waits in memory for the next call on it. It holds what `Run::saved` gives, as
//! values, and the opened world. The script VM stays behind, so a run that goes on from here
//! has a new one, just as after `Run::resume`.
use super::*;
use std::sync::Arc;

pub struct Parked {
    native_plugins: Arc<crate::plugin::PluginRegistry>,
    template: Arc<Project>,
    nav: Navigation,
    simulation: String,
    code: Vec<u8>,
    initial: State,
    state: State,
    inputs: Tape,
    keys: BTreeMap<String, u32>,
    events: Vec<Event>,
    receipts: Vec<Receipt>,
    horizon: u32,
    edits: Vec<Intervention>,
    transitions: Vec<reload::Transition>,
    applied: usize,
    parted: BTreeMap<String, reload::Parted>,
    paused_error: Option<String>,
}
impl Run {
    pub fn park(&self) -> Parked {
        let mut state = self.state.clone();
        if let Some(play) = &mut state.play {
            play.debug = Default::default();
            play.telemetry = Default::default();
        }
        Parked {
            native_plugins: self.native_plugins.clone(),
            template: self.template.clone(),
            nav: self.nav.clone(),
            simulation: self.simulation.clone(),
            code: self.code.clone(),
            initial: self.initial.clone(),
            state,
            inputs: self.inputs.clone(),
            keys: self.keys.clone(),
            events: self.events.clone(),
            receipts: self.receipts.clone(),
            horizon: self.horizon,
            edits: self.edits.clone(),
            transitions: self.transitions.clone(),
            applied: self.applied,
            parted: self.parted.clone(),
            paused_error: self.paused_error.clone(),
        }
    }
}
impl Parked {
    pub fn template(&self) -> &Project {
        &self.template
    }
    /// The run at the tick where it was parked.
    pub fn open(&self) -> Result<Run> {
        let mut run = self.blank()?;
        run.state = self.state.clone();
        run.inputs = self.inputs.clone();
        run.keys = self.keys.clone();
        run.events = self.events.clone();
        run.receipts = self.receipts.clone();
        run.horizon = self.horizon;
        run.edits = self.edits.clone();
        run.transitions = self.transitions.clone();
        run.applied = self.applied;
        run.parted = self.parted.clone();
        run.paused_error = self.paused_error.clone();
        run.cache.push_back(Snapshot { state: run.state.clone(), event_count: run.events.len(), receipt_count: run.receipts.len() });
        Ok(run)
    }
    /// Another run of the same world, at tick 0. After a live patch, the world is that of the
    /// patch and the opening state is not.
    pub fn start(&self, seed: u32, seat: u8) -> Result<Run> {
        let mut run = self.blank()?;
        run.reset(seed, seat)?;
        Ok(run)
    }
    fn blank(&self) -> Result<Run> {
        Ok(Run {
            loading: None,
            opening: None,
            edits: vec![],
            transitions: vec![],
            applied: 0,
            parted: BTreeMap::new(),
            native_plugins: self.native_plugins.clone(),
            template: self.template.clone(),
            state: self.initial.clone(),
            nav: self.nav.clone(),
            simulation: self.simulation.clone(),
            initial: self.initial.clone(),
            rules: Rules::new(&self.code)?,
            code: self.code.clone(),
            inputs: Tape::default(),
            events: vec![],
            receipts: vec![],
            keys: BTreeMap::new(),
            cache: VecDeque::new(),
            temp: Scratch::default(),
            horizon: 0,
            paused_error: None,
            exchange: Default::default(),
            taken: None,
        })
    }
}
