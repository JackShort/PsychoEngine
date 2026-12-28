//! Browser text-entry composition and echo lifetime state for `Surface`.
//! Keeps composition state and commit-scoped echo suppression in the compiled
//! input path while `web/platform.mjs` remains a thin DOM and timer adapter.
use super::{flag, text};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Entry {
    editor: String,
    composing: bool,
    next_commit: u64,
    pending_echo: Option<(u64, String)>,
}

fn route(composing: bool, event: Value, expire: Option<u64>) -> Value {
    match expire {
        Some(token) => json!({"composing": composing, "route": event, "expire": token}),
        None => json!({"composing": composing, "route": event}),
    }
}

fn legacy(v: &Value) -> Value {
    match text(&v["inputType"]) {
        "deleteContentBackward" => json!({"key": "Backspace"}),
        "deleteContentForward" | "deleteByCut" => json!({"key": "Delete"}),
        "insertLineBreak" => json!({"key": "Enter"}),
        _ if !text(&v["text"]).is_empty() => json!({"text": v["text"]}),
        _ => json!({}),
    }
}

impl Entry {
    pub(super) fn composing(&self) -> bool {
        self.composing
    }

    pub(super) fn has_editor(&self) -> bool {
        !self.editor.is_empty()
    }

    pub(super) fn clear_echo(&mut self) {
        self.pending_echo = None;
    }

    pub(super) fn request(&mut self, v: &Value) -> Value {
        match text(&v["mode"]) {
            "" => legacy(v),
            "editor" => {
                let next = text(&v["editor"]);
                if self.editor != next {
                    self.editor.clear();
                    self.editor.push_str(next);
                    self.composing = false;
                    self.pending_echo = None;
                }
                json!({"composing": self.composing})
            }
            "blur" => {
                self.composing = false;
                self.pending_echo = None;
                json!({"composing": false})
            }
            "compositionstart" => {
                self.composing = !self.editor.is_empty();
                self.pending_echo = None;
                json!({"composing": self.composing})
            }
            "compositionupdate" => {
                if !self.composing || self.editor.is_empty() {
                    return json!({"composing": false});
                }
                let data = text(&v["text"]);
                route(
                    true,
                    json!({"type": "composition", "text": data, "node": self.editor}),
                    None,
                )
            }
            "compositionend" => {
                if !self.composing || self.editor.is_empty() {
                    return json!({"composing": false});
                }
                self.composing = false;
                let data = text(&v["text"]);
                let event = json!({"type": "compositionend", "text": data, "node": self.editor});
                if data.is_empty() {
                    self.pending_echo = None;
                    return route(false, event, None);
                }
                self.next_commit += 1;
                let token = self.next_commit;
                self.pending_echo = Some((token, data.to_owned()));
                route(false, event, Some(token))
            }
            "expire" => {
                if let Some(token) = v["token"].as_u64() {
                    if token != 0 && self.pending_echo.as_ref().is_some_and(|(id, _)| *id == token) {
                        self.pending_echo = None;
                    }
                }
                json!({"composing": self.composing})
            }
            "paste" => {
                if self.composing || self.editor.is_empty() {
                    return json!({"composing": self.composing});
                }
                let data = text(&v["text"]);
                if data.is_empty() {
                    return json!({"composing": false});
                }
                self.pending_echo = None;
                route(
                    false,
                    json!({"type": "paste", "text": data, "node": self.editor}),
                    None,
                )
            }
            "input" => {
                if flag(&v["isComposing"]) || self.composing || self.editor.is_empty() {
                    return json!({"composing": self.composing});
                }
                let key = match text(&v["inputType"]) {
                    "deleteContentBackward" => Some("Backspace"),
                    "deleteContentForward" | "deleteByCut" => Some("Delete"),
                    "insertLineBreak" => Some("Enter"),
                    _ => None,
                };
                if let Some(key) = key {
                    self.pending_echo = None;
                    return route(
                        false,
                        json!({"type": "key", "key": key, "node": self.editor}),
                        None,
                    );
                }
                let data = text(&v["text"]);
                if data.is_empty() {
                    return json!({"composing": false});
                }
                let matched = self
                    .pending_echo
                    .take()
                    .is_some_and(|(_, expected)| expected == data);
                if matched {
                    return json!({"composing": false});
                }
                route(
                    false,
                    json!({"type": "text", "text": data, "node": self.editor}),
                    None,
                )
            }
            _ => json!({"composing": self.composing}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Surface;
    use crate::input::{Order, PlayerInput};
    use serde_json::{Value, json};

    fn ask(surface: &mut Surface, input: &mut PlayerInput, q: Value) -> Value {
        surface.request(input, &q)
    }

    #[test]
    fn composition_echo_expiry_only_retires_its_matching_commit() {
        let mut input = PlayerInput::new(Order::Arrival);
        let mut surface = Surface::default();
        let mut edits = Vec::new();

        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"editor","editor":"name"})),
            json!({"composing": false})
        );

        // Commit #1 ("明") before expiry #1 runs.
        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"})),
            json!({"composing": true})
        );
        let c1 = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"compositionend","text":"明"}),
        );
        let tok1 = c1["expire"].as_u64().expect("commit 1 token");
        assert_eq!(tok1, 1);
        edits.push(c1["route"].clone());

        // Commit #2 (same value "明") in the same field before expiry #1 runs.
        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"})),
            json!({"composing": true})
        );
        let c2 = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"compositionend","text":"明"}),
        );
        let tok2 = c2["expire"].as_u64().expect("commit 2 token");
        assert_eq!(tok2, 2);
        edits.push(c2["route"].clone());

        // Deliver Commit #1's stale expiry first, then Commit #2's corresponding echo input event.
        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok1})),
            json!({"composing": false})
        );
        let dup = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertCompositionText","text":"明"}),
        );
        assert!(dup.get("route").is_none(), "commit 2 echo must be suppressed: {dup}");

        // Deliver Commit #2's expiry; a later ordinary input with the same text submits normally.
        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok2})),
            json!({"composing": false})
        );
        assert_eq!(edits.len(), 2);

        let later = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertText","text":"明"}),
        );
        assert_eq!(
            later["route"],
            json!({"type": "text", "text": "明", "node": "name"})
        );
    }

    #[test]
    fn composition_echo_handles_delayed_events_field_changes_blur_and_ordinary_keystrokes() {
        let mut input = PlayerInput::new(Order::Arrival);
        let mut surface = Surface::default();
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"editor","editor":"first"}));

        // 1) Delayed expiry firing during an active composition preserves composing=true.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c1 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"日"}));
        let tok1 = c1["expire"].as_u64().unwrap();
        assert_eq!(tok1, 1);
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        assert_eq!(
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok1})),
            json!({"composing": true})
        );
        let upd = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionupdate","text":"本"}));
        assert_eq!(upd["route"], json!({"type":"composition","text":"本","node":"first"}));
        let c2 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"本"}));
        let tok2 = c2["expire"].as_u64().unwrap();
        assert_eq!(tok2, 2);

        // 2) Field change clears pending echo and never suppresses the same text in the new field.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"editor","editor":"second"}));
        let in_second = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertText","text":"本"}),
        );
        assert_eq!(in_second["route"], json!({"type":"text","text":"本","node":"second"}));
        // Delayed expiry from the old field cannot retire a fresh commit in the new field.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c3 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"本"}));
        let tok3 = c3["expire"].as_u64().unwrap();
        assert_eq!(tok3, 3);
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok2}));
        let echo3 = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertFromComposition","text":"本"}),
        );
        assert!(echo3.get("route").is_none());
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok3}));

        // 3) Focus loss (blur) cancels composition/echo while keeping the focused editor for refocus.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c4 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"明"}));
        let tok4 = c4["expire"].as_u64().unwrap();
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"blur"}));
        let stray_end = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"late"}));
        assert!(stray_end.get("route").is_none());
        let after_blur = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertText","text":"明"}),
        );
        assert_eq!(after_blur["route"], json!({"type":"text","text":"明","node":"second"}));
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok4}));

        // 4) Ordinary keystroke immediately following composition (before expiry) retires unconsumed echo,
        //    while bare modifiers and IME Process keys do not.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c5 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"a"}));
        let tok5 = c5["expire"].as_u64().unwrap();
        ask(&mut surface, &mut input, json!({"kind":"key","code":"ShiftLeft","character":"Shift","editor":true,"editing":true}));
        ask(&mut surface, &mut input, json!({"kind":"key","code":"KeyA","character":"Process","editor":true,"editing":true}));
        ask(&mut surface, &mut input, json!({"kind":"key","code":"KeyA","character":"a","editor":true,"editing":true}));
        let typed_a = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertText","text":"a"}),
        );
        assert_eq!(typed_a["route"], json!({"type":"text","text":"a","node":"second"}));
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok5}));

        // 5) Delayed input after matching expiry submits; cancelled empty composition never swallows Backspace.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c6 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"x"}));
        let tok6 = c6["expire"].as_u64().unwrap();
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok6}));
        let delayed_x = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"insertText","text":"x"}),
        );
        assert_eq!(delayed_x["route"], json!({"type":"text","text":"x","node":"second"}));

        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let cancelled = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":""}));
        assert!(cancelled.get("expire").is_none());
        assert_eq!(cancelled["route"], json!({"type":"compositionend","text":"","node":"second"}));
        let bs = ask(
            &mut surface,
            &mut input,
            json!({"kind":"entry","mode":"input","isComposing":false,"inputType":"deleteContentBackward","text":null}),
        );
        assert_eq!(bs["route"], json!({"type":"key","key":"Backspace","node":"second"}));
    }

    #[test]
    fn composition_echo_retires_once_and_ignores_invalid_tokens_and_modifiers() {
        let mut input = PlayerInput::new(Order::Arrival);
        let mut surface = Surface::default();
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"editor","editor":"field"}));

        // Commit #1 with its own echo BEFORE Commit #2, then Commit #2, then stale expire #1 -> echo #2.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c1 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"明"}));
        let tok1 = c1["expire"].as_u64().unwrap();
        assert!(ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"明"})).get("route").is_none());

        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c2 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"明"}));
        let tok2 = c2["expire"].as_u64().unwrap();
        assert_eq!(tok2, 2);

        // Invalid tokens, bare modifiers, and stale tok1 must NOT clear commit #2's pending echo.
        for bad in [json!(0), json!(-1), json!(1.5), json!("2"), json!(null), json!(tok1)] {
            ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":bad}));
        }
        ask(&mut surface, &mut input, json!({"kind":"key","code":"ShiftLeft","character":"Shift","editor":true,"editing":true}));
        ask(&mut surface, &mut input, json!({"kind":"key","code":"KeyA","character":"Process","editor":true,"editing":true}));
        // Matching echo #2 is consumed once.
        assert!(ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"明"})).get("route").is_none());
        // A second identical input right after echo #2 IS a real edit.
        let real = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"明"}));
        assert_eq!(real["route"], json!({"type":"text","text":"明","node":"field"}));
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok2}));

        // Non-matching virtual keyboard input and paste both retire an unconsumed echo.
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c3 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"a"}));
        let tok3 = c3["expire"].as_u64().unwrap();
        let b = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"b"}));
        assert_eq!(b["route"], json!({"type":"text","text":"b","node":"field"}));
        let a = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"a"}));
        assert_eq!(a["route"], json!({"type":"text","text":"a","node":"field"}));
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok3}));

        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionstart"}));
        let c4 = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"compositionend","text":"p"}));
        let tok4 = c4["expire"].as_u64().unwrap();
        let pasted = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"paste","text":"p"}));
        assert_eq!(pasted["route"], json!({"type":"paste","text":"p","node":"field"}));
        let typed_p = ask(&mut surface, &mut input, json!({"kind":"entry","mode":"input","isComposing":false,"text":"p"}));
        assert_eq!(typed_p["route"], json!({"type":"text","text":"p","node":"field"}));
        ask(&mut surface, &mut input, json!({"kind":"entry","mode":"expire","token":tok4}));
    }
}
