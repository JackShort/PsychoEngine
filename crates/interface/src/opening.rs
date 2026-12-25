//! The engine's own panel while a save opens. That can take a minute, and a game whose interface
//! says nothing about it would stand still without a word.
use super::{Map, Set, Surface, Value, json};
use world::caption::Caption;

const PANEL: &str = "engine-opening";
const CANCEL: &str = "engine-opening-cancel";
/// Whoever presses Continue twice does not mean the Cancel button that came up in between.
const SETTLE: f32 = 400.;
/// By language: a save opens, a recording opens, and turning back.
const TEXTS: [[&str; 4]; 7] = [
    ["en", "Opening your save", "Opening the replay", "Cancel"],
    ["de", "Spielstand wird geöffnet", "Aufzeichnung wird geöffnet", "Abbrechen"],
    ["es", "Abriendo la partida guardada", "Abriendo la repetición", "Cancelar"],
    ["fr", "Ouverture de la sauvegarde", "Ouverture de l’enregistrement", "Annuler"],
    ["it", "Apertura del salvataggio", "Apertura della registrazione", "Annulla"],
    ["nl", "Opgeslagen spel wordt geopend", "Opname wordt geopend", "Annuleren"],
    ["pt", "Abrindo o jogo salvo", "Abrindo a gravação", "Cancelar"],
];
fn text(row: usize, locale: &str) -> String {
    let all = TEXTS.iter().map(|t| (t[0].into(), t[row].into())).collect::<Map<_, _>>();
    Caption::Many(all).read(locale).into()
}

/// Whether this is an element of the panel. It takes no rule from the game's style sheet.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with(PANEL)
}

/// What the panel shows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Opening {
    replay: bool,
    percent: u64,
}
impl Opening {
    pub fn piece(self, locale: &str) -> Value {
        let title = text(1 + usize::from(self.replay), locale);
        let percent = format!("{}%", self.percent);
        let element = |tag: &str, id: &str, mut props: Value, style: Value, text: &str, children: Value| {
            props["id"] = json!(format!("{PANEL}{id}"));
            props["style"] = style;
            json!({"tag":tag,"props":props,"children":children,"text":text})
        };
        element("screen", "", json!({}), json!({"position":"absolute","inset":"0px","zIndex":1_000_000,"color":"#ffffff","fontFamily":"system","lineHeight":1.3,"alignItems":"center","justifyContent":"center","background":"#000000a6"}), "", json!([
            element("dialog", "-box", json!({"aria-label":title,"onDismiss":CANCEL}),
                json!({"flexDirection":"column","alignItems":"stretch","width":"360px","maxWidth":"92%","padding":"24px","gap":"16px","border":"1px solid #ffffff2e","borderRadius":"8px","background":"#16191c"}), "", json!([
                element("panel", "-top", json!({}), json!({"justifyContent":"space-between","alignItems":"baseline","gap":"16px"}), "", json!([
                    element("text", "-title", json!({"role":"status"}), json!({"flexShrink":1,"fontSize":"19px"}), &title, json!([])),
                    element("text", "-percent", json!({"aria-hidden":true}), json!({"fontSize":"16px","color":"#c9ced3"}), &percent, json!([])),
                ])),
                element("panel", "-bar", json!({"role":"progressbar","aria-label":title,"min":0,"max":100,"value":self.percent}),
                    json!({"height":"6px","borderRadius":"3px","background":"#ffffff33"}), "", json!([
                    element("panel", "-done", json!({}), json!({"width":percent,"height":"6px","borderRadius":"3px","background":"#ffffff"}), "", json!([])),
                ])),
                element("button", "-cancel", json!({"onPress":CANCEL,"autofocus":true}),
                    json!({"alignSelf":"flex-end","minWidth":"110px","minHeight":"44px","padding":"10px 18px","alignItems":"center","justifyContent":"center","fontSize":"17px","border":"2px solid #ffffff","borderRadius":"4px","background":"#2b3136"}), &text(3, locale), json!([])),
            ])),
        ]))
    }
}
impl Surface {
    /// What the engine's own panel has to show with this view: nothing, unless a save opens and the
    /// view does not look at that. One that takes all of `game` along unseen does not count.
    pub(crate) fn untold(&self, opening: Option<&Value>, read: &Set<String>) -> Option<Opening> {
        let opening = opening.filter(|v| v.is_object())?;
        let told = self.names_opening && read.contains("opening");
        if told || self.package.config.plane.is_some() {
            return None;
        }
        let [tick, ticks] = ["tick", "ticks"].map(|k| opening[k].as_u64().unwrap_or(0));
        Some(Opening { replay: opening["kind"] == "replay", percent: (tick * 100 / ticks.max(1)).min(100) })
    }
    /// A save began to open at the time of a view, or none opens.
    pub(crate) fn opens(&mut self, opens: bool, time: f32) {
        self.opens_since = opens.then(|| self.opens_since.unwrap_or(time));
    }
    /// Whether these events can't mean to turn back, on the engine's panel or on the game's own:
    /// something was pressed right after it came up. Escape and Back count at once.
    pub(crate) fn slip(&self, events: &[Value], time: f32) -> bool {
        self.opens_since.is_some_and(|since| time - since < SETTLE)
            && events.iter().any(|e| e["kind"] == "press")
            && !events.iter().any(|e| e["kind"] == "dismiss" || e["kind"] == "key")
    }
    /// What happens on the panel is the engine's, and the game hears nothing of it.
    pub(crate) fn hear_panel(&mut self) {
        if self.shown_opening.is_none() {
            return;
        }
        let slip = self.slip(&self.router.events, self.last_ms);
        let mut cancel = false;
        self.router.events.retain(|e| {
            let own = owns(e["id"].as_str().unwrap_or(""));
            // A press beside the box is too easy a slip for that.
            cancel |= own && e["action"] == CANCEL && e["detail"]["reason"] != "backdrop";
            !own
        });
        if cancel && !slip && self.commands.len() < super::MAX_COMMANDS {
            self.commands.push(json!({"kind":"platform","name":"cancelLoad","data":{}}));
        }
    }
}
