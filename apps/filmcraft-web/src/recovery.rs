//! Auto-save and crash recovery in OPFS (the desktop recovery journal, mapped to the browser).
//!
//! - While the project has unsaved changes, a snapshot is written every few seconds to
//!   `recovery/snapshot.fcproj` with `recovery/meta.json` saying it is dirty; once the project is
//!   saved (downloaded) the meta is marked clean.
//! - Imported media are copied to `media/<name>` (the browser streams the copy; nothing goes
//!   through wasm memory), so the snapshot's `/files/<name>` references resolve after a reload.
//! - At start-up a dirty snapshot is reopened (`?norecover` skips it, `?fresh` also skips the media).
//!   A skipped snapshot stays dirty until this session writes its own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use filmcraft_engine::Session;
use serde_json::{Value, json};

use crate::opfs;
use crate::recovery_guard::{self, Start};
use craft::platform::autosave::{Autosave as Timer, AutosaveDoc, AutosaveDue};

const SNAPSHOT: &str = "recovery/snapshot.fcproj";
const META: &str = "recovery/meta.json";
/// Media larger than this are not copied to OPFS.
const KEEP_MAX: f64 = 4.0 * 1024.0 * 1024.0 * 1024.0;

/// A finished OPFS write, reported back to the next [`Autosave::tick`].
enum Outcome {
    Snapshot { revision: u64, ok: bool },
    Clean { ok: bool },
}

/// Schedules browser recovery writes for the current session.
pub struct Autosave {
    policy: Timer,
    outcomes: Rc<RefCell<Vec<Outcome>>>,
    /// A snapshot write has started this session.
    started: bool,
}

impl Default for Autosave {
    /// Default policy with a monotonic host clock, so hidden-tab logic never uses a stale egui input time.
    fn default() -> Self {
        Self { policy: Timer::new(Some(web_time::Duration::from_secs(5))), outcomes: Rc::default(), started: false }
    }
}

impl Autosave {
    /// What to write now for `doc`. The timer's clock starts at its first call (page load) and paces the writes; the
    /// session's first unsaved changes are written at once instead of waiting for that first interval to end.
    fn due(&mut self, now: web_time::Instant, doc: AutosaveDoc) -> AutosaveDue {
        if doc.dirty && !self.started {
            self.policy.autosave_now();
        }
        let due = self.policy.due(now, [doc]);
        self.started |= !due.save.is_empty();
        due
    }

    /// Called every frame.
    pub fn tick(&mut self, s: &Session, ctx: &egui::Context) {
        if !opfs::available() {
            return;
        }
        let now = web_time::Instant::now();
        for o in self.outcomes.borrow_mut().drain(..) {
            match o {
                Outcome::Snapshot { revision, ok } => {
                    self.policy.finished(0, revision, if ok { Ok(()) } else { Err("OPFS write failed".into()) });
                }
                Outcome::Clean { ok } => self.policy.discarded(0, if ok { Ok(()) } else { Err("OPFS write failed".into()) }),
            }
        }
        let due = self.due(now, AutosaveDoc { id: 0, revision: s.revision, dirty: s.revision != s.saved_revision });
        if !due.save.is_empty() {
            let revision = s.revision;
            // Snapshot and meta both have to land; either failing retries the pair.
            let failed = Rc::new(Cell::new(false));
            let left = Rc::new(Cell::new(2u8));
            let done = |out: Rc<RefCell<Vec<Outcome>>>, failed: Rc<Cell<bool>>, left: Rc<Cell<u8>>, ctx: egui::Context| -> opfs::Done {
                Box::new(move |ok| {
                    failed.set(failed.get() || !ok);
                    left.set(left.get().saturating_sub(1));
                    if left.get() == 0 {
                        out.borrow_mut().push(Outcome::Snapshot { revision, ok: !failed.get() });
                        ctx.request_repaint();
                    }
                })
            };
            let meta = json!({"dirty": true, "name": s.project.name, "revision": s.revision});
            let d1 = done(self.outcomes.clone(), failed.clone(), left.clone(), ctx.clone());
            let d2 = done(self.outcomes.clone(), failed, left, ctx.clone());
            opfs::write_then(SNAPSHOT.into(), filmcraft_format::encode(&s.project, false), Some(d1));
            opfs::write_then(META.into(), meta.to_string().into_bytes(), Some(d2));
        }
        if !due.discard.is_empty() {
            let (out, ctx) = (self.outcomes.clone(), ctx.clone());
            let done: opfs::Done = Box::new(move |ok| {
                out.borrow_mut().push(Outcome::Clean { ok });
                ctx.request_repaint();
            });
            opfs::write_then(META.into(), json!({"dirty": false}).to_string().into_bytes(), Some(done));
        }
        if let Some(deadline) = self.policy.deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(now));
        }
    }
}

/// Seed or clear a recovery snapshot for the next page load.
pub fn seed(project: Option<Vec<u8>>, name: &str, done: opfs::Done) {
    if !opfs::available() {
        return done(false);
    }
    let Some(bytes) = project else {
        return opfs::write_then(META.into(), json!({"dirty": false}).to_string().into_bytes(), Some(done));
    };
    let meta = json!({"dirty": true, "name": name, "revision": 0});
    let write_meta: opfs::Done = Box::new(move |ok| {
        if ok {
            opfs::write_then(META.into(), meta.to_string().into_bytes(), Some(done));
        } else {
            done(false);
        }
    });
    opfs::write_then(SNAPSHOT.into(), bytes, Some(write_meta));
}

/// The unsaved snapshot of a session that ended without saving: (file name, bytes).
pub async fn load_snapshot() -> Option<(String, Vec<u8>)> {
    if !opfs::available() {
        return None;
    }
    let meta: Value = serde_json::from_slice(&opfs::read(META).await?).ok()?;
    if meta.get("dirty").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let bytes = opfs::read(SNAPSHOT).await?;
    let name = meta.get("name").and_then(Value::as_str).unwrap_or("Recovered").to_string();
    Some((format!("{name}.fcproj"), bytes))
}

/// Keep a copy of an imported file in OPFS (background).
pub fn keep_media(path: &str, file: &web_sys::File) {
    if !opfs::available() || file.size() > KEEP_MAX {
        return;
    }
    let Some(name) = path.strip_prefix("/files/").map(str::to_string) else { return };
    let blob: web_sys::Blob = file.clone().into();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = opfs::store_blob(&format!("media/{name}"), &blob).await {
            log::warn!("keeping {name} in OPFS: {e:?}");
        }
    });
}

/// Register the media kept in OPFS under their `/files/` paths; returns how many.
pub async fn restore_media() -> usize {
    let files = opfs::files_in("media").await;
    let n = files.len();
    for (name, f) in files {
        crate::fs::register_blob(&name, f.into());
    }
    n
}

/// DSPV: what start-up found in OPFS.
pub struct Startup {
    /// Media copies registered.
    pub restored: usize,
    /// The unsaved snapshot to reopen: (file name, bytes).
    pub recovered: Option<(String, Vec<u8>)>,
    /// Said to the user when an autosave was put aside instead of reopened.
    pub skipped: Option<String>,
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

fn marker_set() -> bool {
    storage().and_then(|s| s.get_item(recovery_guard::KEY).ok()).flatten().is_some()
}

fn set_marker() {
    if let Some(s) = storage() {
        let _ = s.set_item(recovery_guard::KEY, &js_sys::Date::now().to_string());
    }
}

fn clear_marker() {
    if let Some(s) = storage() {
        let _ = s.remove_item(recovery_guard::KEY);
    }
}

/// DSPV: decide what to reopen (see [`recovery_guard`]). Reopening an autosave sets a `localStorage` marker that is removed once the editor
/// has stayed up; a start that finds the marker still set puts the autosave aside (still downloadable through
/// `filmcraft.crashedSnapshot()`) and starts clean, so an autosave that crashes the page cannot do it again on every reload.
///
/// In host mode (`in_host_mode`: the host sends the document to edit) nothing from an earlier visit comes back: no snapshot, no media,
/// and the marker is not read. `?fresh` also skips the media copies; `?norecover` only the snapshot.
pub async fn startup(in_host_mode: bool, fresh: bool, no_recover: bool, force: bool) -> Startup {
    let none = Startup { restored: 0, recovered: None, skipped: None };
    if in_host_mode || !opfs::available() {
        return none;
    }
    match recovery_guard::start(marker_set(), fresh || no_recover, force) {
        Start::Skip => Startup { restored: if fresh { 0 } else { restore_media().await }, ..none },
        Start::SkipCrashed => {
            clear_marker();
            let Some((name, bytes)) = load_snapshot().await else { return none };
            opfs::write(recovery_guard::ASIDE.into(), bytes);
            opfs::write(META.into(), json!({"dirty": false, "crashedName": name}).to_string().into_bytes());
            let note = format!("The last autosave of {name} stopped the editor when it was reopened, so it was not reopened. It is kept in this browser.");
            Startup { skipped: Some(note), ..none }
        }
        Start::Recover => {
            let recovered = load_snapshot().await;
            if recovered.is_none() {
                return Startup { restored: restore_media().await, ..none };
            }
            set_marker();
            wasm_bindgen_futures::spawn_local(async {
                crate::fs::sleep((recovery_guard::SETTLE_S * 1000.0) as i32).await;
                clear_marker();
            });
            Startup { restored: restore_media().await, recovered, skipped: None }
        }
    }
}

/// DSPV: the autosave that was put aside by [`startup`], if any.
pub async fn crashed_snapshot() -> Option<Vec<u8>> {
    opfs::read(recovery_guard::ASIDE).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use web_time::{Duration, Instant};

    /// The first unsaved change is written at once, not when the interval that started at page load ends; later
    /// changes wait for the interval.
    #[test]
    fn first_dirty_revision_is_written_at_once() {
        let mut autosave = Autosave::default();
        let load = Instant::now();
        let doc = |revision: u64| AutosaveDoc { id: 0, revision, dirty: revision != 0 };
        assert!(autosave.due(load, doc(0)).save.is_empty(), "a clean project writes nothing");
        let edit = load + Duration::from_secs(1);
        assert_eq!(autosave.due(edit, doc(1)).save, vec![0], "the first change is written at once");
        autosave.policy.finished(0, 1, Ok(()));
        assert!(autosave.due(edit + Duration::from_secs(1), doc(2)).save.is_empty(), "the next one waits for the interval");
        assert_eq!(autosave.due(edit + Duration::from_secs(5), doc(2)).save, vec![0]);
    }
}
