//! One tightly bounded, clickable surface for each covered sidebar row.
use super::inbox_window::Row;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Instant,
};
use tauri::{AppHandle, Emitter, Manager};

const MAX_SLOTS: usize = 4;

pub(super) fn label(slot: usize) -> String {
    format!("popup-peek-{slot}")
}

pub(super) fn is_label(label: &str) -> bool {
    label.starts_with("popup-peek-")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum PeekPhase {
    Hidden,
    Waiting,
    Caught,
}

/// The display fields shared with the compact list, without message bodies or answers.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PeekRow {
    pub id: String,
    pub badge: String,
    pub title: String,
    pub session: Option<String>,
    pub agent: String,
    #[serde(default)]
    pub agent_kind: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub summary_clipped: bool,
    pub kind: String,
    #[serde(default)]
    pub mark: Option<serde_json::Value>,
    pub arrived: u64,
    pub draft: bool,
    pub unread: bool,
    pub host: Option<String>,
    #[serde(default)]
    pub host_icon: Option<String>,
    #[serde(default)]
    pub show_host: bool,
    #[serde(default)]
    pub note_count: usize,
    #[serde(default)]
    pub report_count: usize,
}

#[derive(Clone, Serialize)]
struct PeekStateEvent {
    #[serde(rename = "clipTop")]
    clip_top: f64,
    id: String,
    phase: PeekPhase,
    row: PeekRow,
}

pub(super) struct PeekRequest {
    pub id: String,
    pub row: PeekRow,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub clip_top: f64,
}

struct Slot {
    assigned: Instant,
    state: PeekStateEvent,
}

#[derive(Default)]
pub(super) struct Peek {
    epoch: AtomicU64,
    slots: Mutex<Vec<Option<Slot>>>,
}

#[cfg(target_os = "macos")]
fn surface(app: &AppHandle, slot: usize) -> tauri::Result<tauri::WebviewWindow> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    let label = label(slot);
    if let Some(window) = app.get_webview_window(&label) {
        return Ok(window);
    }
    let config = crate::config::AppConfig::load_without_secrets();
    let lang = crate::i18n::Lang::resolve(&config.general.language);
    let mut url = format!(
        "secondary.html?view=popup-peek&slot={slot}&lang={}",
        lang.code()
    );
    super::inbox_window::append_theme(&mut url, config.general.theme);
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.as_str().into()))
        .title("AskHuman")
        .decorations(false)
        .visible(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .skip_taskbar(true)
        .disable_drag_drop_handler()
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(false)
        .transparent(true)
        .shadow(false)
        .theme(super::window_theme(&config));
    let window = super::lock_window_navigation(builder, app.config(), &url)?.build()?;
    let w = window.clone();
    window.run_on_main_thread(move || {
        if let Ok(ptr) = w.ns_window() {
            // SAFETY: the window belongs to the running UI thread.
            let native = unsafe { &*ptr.cast::<objc2_app_kit::NSWindow>() };
            native.setLevel(26);
            native.setCollectionBehavior(
                native.collectionBehavior()
                    | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        }
        super::popup_activation::observe_peek(&w, slot);
    })?;
    Ok(window)
}

fn occupied(slots: &mut [Option<Slot>]) -> impl Iterator<Item = (usize, &mut Slot)> {
    slots
        .iter_mut()
        .enumerate()
        .filter_map(|(i, slot)| slot.as_mut().map(|s| (i, s)))
}

impl Peek {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .any(|s| s.state.id == id)
    }

    fn assign(&self, epoch: u64, id: String, row: PeekRow, clip_top: f64) -> Option<(usize, bool)> {
        let mut slots = self.slots.lock().unwrap();
        // A dismissal during the asynchronous flight measurement invalidates the whole batch.
        if self.epoch() != epoch {
            return None;
        }
        let existing = occupied(&mut slots)
            .find(|(_, slot)| slot.state.id == id || slot.state.row.id == row.id);
        let index = if let Some((index, slot)) = existing {
            if slot.state.id == id {
                slot.state.row = row;
                slot.state.clip_top = clip_top;
                return Some((index, false));
            }
            index
        } else if let Some(free) = slots.iter().position(Option::is_none) {
            free
        } else if slots.len() < MAX_SLOTS {
            slots.push(None);
            slots.len() - 1
        } else {
            // Let a badge finish its flight before reusing its socket whenever possible.
            occupied(&mut slots)
                .min_by_key(|(_, slot)| (slot.state.phase != PeekPhase::Caught, slot.assigned))
                .unwrap()
                .0
        };
        let evicted = slots[index].replace(Slot {
            assigned: Instant::now(),
            state: PeekStateEvent {
                clip_top,
                id,
                row,
                phase: PeekPhase::Hidden,
            },
        });
        Some((index, evicted.is_some()))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn prepare(
        &self,
        app: &AppHandle,
        epoch: u64,
        requests: Vec<PeekRequest>,
    ) -> tauri::Result<()> {
        for req in requests {
            let Some((index, evicted)) = self.assign(epoch, req.id, req.row, req.clip_top) else {
                break;
            };
            let window = surface(app, index)?;
            if evicted {
                window.hide()?;
                window.emit_to(window.label(), "popup-peek-clear", ())?;
            }
            super::inbox_flight::cover(
                &window,
                tauri::LogicalPosition::new(req.x, req.y),
                tauri::LogicalSize::new(req.width, req.height),
            )?;
            self.sync(app, index)?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn prepare(
        &self,
        _app: &AppHandle,
        _epoch: u64,
        _requests: Vec<PeekRequest>,
    ) -> tauri::Result<()> {
        Ok(())
    }

    fn advance(&self, id: &str, phase: PeekPhase) -> Option<(usize, bool)> {
        let mut slots = self.slots.lock().unwrap();
        let (index, slot) = occupied(&mut slots).find(|(_, slot)| slot.state.id == id)?;
        if slot.state.phase >= phase {
            return None;
        }
        let hidden = slot.state.phase == PeekPhase::Hidden;
        slot.state.phase = phase;
        Some((index, hidden))
    }

    #[cfg(any(target_os = "macos", test))]
    fn live_state(&self, slot: usize, id: &str) -> Option<PeekStateEvent> {
        self.slots
            .lock()
            .unwrap()
            .get(slot)
            .and_then(Option::as_ref)
            .filter(|s| s.state.id == id && s.state.phase != PeekPhase::Hidden)
            .map(|s| s.state.clone())
    }

    #[cfg(any(target_os = "macos", test))]
    fn slot_phase(&self, slot: usize) -> Option<PeekPhase> {
        self.slots
            .lock()
            .unwrap()
            .get(slot)
            .and_then(Option::as_ref)
            .map(|s| s.state.phase)
    }

    fn reveal(&self, app: &AppHandle, id: &str, phase: PeekPhase) -> tauri::Result<()> {
        let Some((index, hidden)) = self.advance(id, phase) else {
            return Ok(());
        };
        #[cfg(target_os = "macos")]
        {
            let app_handle = app.clone();
            let id = id.to_owned();
            // Serialize show/hide on the AppKit main thread and re-check live assignment so a
            // dismissal on activation or Space change cannot be resurrected by a queued reveal.
            app.run_on_main_thread(move || {
                let Some(state) = app_handle
                    .state::<super::inbox_window::Mini>()
                    .peek
                    .live_state(index, &id)
                else {
                    return;
                };
                let label = label(index);
                if hidden {
                    if let Some(window) = app_handle.get_webview_window(&label) {
                        let _ = window.show();
                    }
                }
                let _ = app_handle.emit_to(label.as_str(), "popup-peek-state", state);
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            if hidden {
                if let Some(window) = app.get_webview_window(&label(index)) {
                    window.show()?;
                }
            }
            self.sync(app, index)
        }
    }

    pub(super) fn show(&self, app: &AppHandle, id: &str) -> tauri::Result<()> {
        self.reveal(app, id, PeekPhase::Waiting)
    }

    pub(super) fn caught(&self, app: &AppHandle, id: &str) -> tauri::Result<()> {
        self.reveal(app, id, PeekPhase::Caught)
    }

    pub(super) fn sync(&self, app: &AppHandle, slot: usize) -> tauri::Result<()> {
        let state = self
            .slots
            .lock()
            .unwrap()
            .get(slot)
            .and_then(Option::as_ref)
            .map(|s| s.state.clone());
        if let Some(state) = state {
            app.emit_to(label(slot).as_str(), "popup-peek-state", state)?;
        }
        Ok(())
    }

    // Release the state lock before dispatching any native window operations.
    fn remove_if(&self, mut matches: impl FnMut(usize, &mut PeekStateEvent) -> bool) -> Vec<usize> {
        let mut slots = self.slots.lock().unwrap();
        let mut removed = Vec::new();
        for (index, slot) in slots.iter_mut().enumerate() {
            if slot.as_mut().is_some_and(|s| matches(index, &mut s.state)) {
                *slot = None;
                removed.push(index);
            }
        }
        removed
    }

    fn hide(app: &AppHandle, slots: Vec<usize>) {
        if slots.is_empty() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let app_handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let peek = &app_handle.state::<super::inbox_window::Mini>().peek;
                for index in slots {
                    let phase = peek.slot_phase(index);
                    if matches!(phase, Some(PeekPhase::Waiting | PeekPhase::Caught)) {
                        continue;
                    }
                    let label = label(index);
                    if let Some(window) = app_handle.get_webview_window(&label) {
                        let _ = window.hide();
                        if phase.is_none() {
                            let _ = app_handle.emit_to(label.as_str(), "popup-peek-clear", ());
                        }
                    }
                }
            });
        }
        #[cfg(not(target_os = "macos"))]
        for index in slots {
            let label = label(index);
            if let Some(window) = app.get_webview_window(&label) {
                let _ = window.hide();
                let _ = app.emit_to(label.as_str(), "popup-peek-clear", ());
            }
        }
    }

    pub(super) fn dismiss(&self, app: &AppHandle, id: &str) {
        Self::hide(app, self.remove_if(|_, state| state.id == id));
    }

    fn reconcile(&self, rows: &[Row], arrivals: &[String]) -> (Vec<usize>, Vec<usize>) {
        let mut changed = Vec::new();
        let removed = self.remove_if(|index, state| {
            if state.phase != PeekPhase::Caught {
                return !arrivals.contains(&state.id);
            }
            let Some(row) = rows
                .iter()
                .find(|row| row.members.contains(&state.id) || row.members.contains(&state.row.id))
            else {
                return true;
            };
            if state.row != row.display {
                state.row = row.display.clone();
                changed.push(index);
            }
            false
        });
        (removed, changed)
    }

    pub(super) fn retain(&self, app: &AppHandle, rows: &[Row], arrivals: &[String]) {
        let (removed, changed) = self.reconcile(rows, arrivals);
        Self::hide(app, removed);
        for index in changed {
            let _ = self.sync(app, index);
        }
    }

    fn invalidate(&self) -> Vec<usize> {
        let mut slots = self.slots.lock().unwrap();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        slots
            .drain(..)
            .enumerate()
            .filter_map(|(i, slot)| slot.map(|_| i))
            .collect()
    }

    pub(super) fn clear(&self, app: &AppHandle) {
        Self::hide(app, self.invalidate());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> PeekRow {
        PeekRow {
            id: id.into(),
            ..PeekRow::default()
        }
    }

    fn assign(peek: &Peek, id: &str, representative: &str) -> (usize, bool) {
        peek.assign(peek.epoch(), id.into(), row(representative), 0.)
            .unwrap()
    }

    fn live(id: &str, members: &[&str]) -> Row {
        serde_json::from_value(serde_json::json!({
            "id":id, "members":members, "title":"Title", "sequence":1, "arrived":3, "agent":"Agent",
            "body":"", "question":"", "answers":[], "badge":"askhuman", "kind":"ask",
            "draft":false, "unread":true, "droppable":false
        }))
        .unwrap()
    }

    #[test]
    fn dismissal_invalidates_an_in_flight_measurement_even_before_the_first_slot() {
        let peek = Peek::default();
        let epoch = peek.epoch();
        assert!(peek.invalidate().is_empty());
        assert_eq!(peek.assign(epoch, "a".into(), row("a"), 0.), None);
        assert_eq!(peek.advance("a", PeekPhase::Waiting), None);
        assert_eq!(assign(&peek, "b", "b"), (0, false));
    }

    #[test]
    fn retargeting_preserves_the_phase_and_reuses_free_slots() {
        let peek = Peek::default();
        assert_eq!(assign(&peek, "a", "a"), (0, false));
        assert_eq!(assign(&peek, "b", "b"), (1, false));
        assert_eq!(peek.advance("b", PeekPhase::Waiting), Some((1, true)));
        assert_eq!(
            peek.assign(peek.epoch(), "b".into(), row("group"), 8.),
            Some((1, false))
        );
        assert_eq!(peek.remove_if(|_, s| s.id == "a"), [0]);
        assert_eq!(assign(&peek, "d", "d"), (0, false));
        let slots = peek.slots.lock().unwrap();
        assert_eq!(slots.len(), 2);
        let state = &slots[1].as_ref().unwrap().state;
        assert_eq!(state.phase, PeekPhase::Waiting);
        assert_eq!(state.row.id, "group");
        assert_eq!(state.clip_top, 8.);
    }

    #[test]
    fn a_new_arrival_in_the_same_group_waits_for_its_own_takeoff() {
        for phase in [PeekPhase::Waiting, PeekPhase::Caught] {
            let peek = Peek::default();
            assign(&peek, "a", "group");
            assert_eq!(peek.advance("a", phase), Some((0, true)));
            assert_eq!(assign(&peek, "b", "group"), (0, true));
            assert_eq!(peek.advance("a", PeekPhase::Caught), None);
            assert_eq!(peek.advance("b", PeekPhase::Waiting), Some((0, true)));
        }
    }

    #[test]
    fn takeoff_and_landing_are_monotonic_even_if_the_first_event_is_late() {
        let peek = Peek::default();
        assign(&peek, "a", "a");
        assert_eq!(peek.advance("a", PeekPhase::Waiting), Some((0, true)));
        assert_eq!(peek.advance("a", PeekPhase::Waiting), None);
        assert_eq!(peek.advance("a", PeekPhase::Caught), Some((0, false)));
        assert_eq!(peek.advance("a", PeekPhase::Waiting), None);
        assign(&peek, "b", "b");
        assert_eq!(peek.advance("b", PeekPhase::Caught), Some((1, true)));
        assert_eq!(peek.invalidate(), [0, 1]);
        assert!(!peek.contains("a"));
        assert_eq!(peek.advance("b", PeekPhase::Waiting), None);
    }

    #[test]
    fn a_fifth_row_evicts_the_oldest_caught_slot_before_a_waiting_one() {
        let peek = Peek::default();
        for (i, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            assert_eq!(assign(&peek, id, id), (i, false));
            let phase = if i == 0 {
                PeekPhase::Waiting
            } else {
                PeekPhase::Caught
            };
            assert_eq!(peek.advance(id, phase), Some((i, true)));
        }
        assert_eq!(assign(&peek, "e", "e"), (1, true));
        assert_eq!(assign(&peek, "f", "f"), (2, true));
        assert_eq!(peek.slots.lock().unwrap().len(), 4);
    }

    #[test]
    fn a_live_group_cannot_keep_a_cancelled_flight_waiting() {
        let peek = Peek::default();
        assign(&peek, "a", "first");
        assign(&peek, "b", "second");
        assert_eq!(peek.advance("b", PeekPhase::Waiting), Some((1, true)));
        let rows = [
            live("first", &["first", "a"]),
            live("second", &["second", "b"]),
        ];
        assert_eq!(
            peek.reconcile(&rows, &["a".into(), "b".into()]),
            (vec![], vec![])
        );
        let remaining = [live("first", &["first"]), live("second", &["second"])];
        assert_eq!(peek.reconcile(&remaining, &[]), (vec![0, 1], vec![]));
    }

    #[test]
    fn caught_row_tracks_the_live_representative_and_its_display_fields() {
        let peek = Peek::default();
        assign(&peek, "note", "old");
        assert_eq!(peek.advance("note", PeekPhase::Caught), Some((0, true)));
        let mut rows = [live("new", &["new", "note"])];
        assert_eq!(peek.reconcile(&rows, &[]), (vec![], vec![0]));
        rows[0].members.remove(1);
        assert_eq!(peek.reconcile(&rows, &[]), (vec![], vec![]));
        rows[0].display.unread = false;
        assert_eq!(peek.reconcile(&rows, &[]), (vec![], vec![0]));
        {
            let slots = peek.slots.lock().unwrap();
            let state = &slots[0].as_ref().unwrap().state;
            assert_eq!(state.phase, PeekPhase::Caught);
            assert_eq!(state.id, "note");
            assert_eq!(state.row.id, "new");
            assert!(!state.row.unread);
        }
        assert_eq!(peek.reconcile(&[], &[]), (vec![0], vec![]));
    }

    #[test]
    fn queued_reveal_and_hide_check_live_slot_ownership() {
        let peek = Peek::default();
        assign(&peek, "a", "a");
        assert_eq!(peek.slot_phase(0), Some(PeekPhase::Hidden));
        assert!(peek.live_state(0, "a").is_none());
        assert_eq!(peek.advance("a", PeekPhase::Waiting), Some((0, true)));
        assert_eq!(peek.slot_phase(0), Some(PeekPhase::Waiting));
        assert_eq!(
            peek.live_state(0, "a").map(|s| s.phase),
            Some(PeekPhase::Waiting)
        );
        assert!(peek.live_state(0, "other").is_none());
        assert_eq!(peek.invalidate(), [0]);
        assert_eq!(peek.slot_phase(0), None);
        assert!(peek.live_state(0, "a").is_none());
        assign(&peek, "b", "b");
        assert_eq!(peek.slot_phase(0), Some(PeekPhase::Hidden));
        assert!(peek.live_state(0, "a").is_none());
        assert_eq!(peek.advance("b", PeekPhase::Waiting), Some((0, true)));
        assert_eq!(peek.slot_phase(0), Some(PeekPhase::Waiting));
        assert_eq!(
            peek.live_state(0, "b").map(|s| s.phase),
            Some(PeekPhase::Waiting)
        );
        assert!(peek.live_state(0, "a").is_none());
        assert_eq!(peek.advance("b", PeekPhase::Caught), Some((0, false)));
        assert_eq!(peek.slot_phase(0), Some(PeekPhase::Caught));
        assert_eq!(
            peek.live_state(0, "b").map(|s| s.phase),
            Some(PeekPhase::Caught)
        );
    }
}
