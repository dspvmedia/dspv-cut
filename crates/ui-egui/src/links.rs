//! Project links (Help menu, About dialog, Home screen).
//!
//! DSPV fork: upstream also links the ArtCraft Discord, the ArtCraft website and FilmCraft's page
//! there (Help menu, About, a header button and Home). The ArtCraft brand terms do not let a
//! modified version present itself as an ArtCraft product or part of its community, so those links
//! are removed; the only credit is the plain-text "Based on FilmCraft by the ArtCraft team" in
//! About. `no_artcraft_community_links` below keeps them from coming back with an upstream sync.
//!
//! DSPV fork: these links also pointed at upstream's repository, its issue tracker and its docs, and
//! Help and About said FilmCraft. DSPV Cut is a modified build, so its links go to the public fork it
//! is built from (the `dspv/nlog-transform` branch: the fork's `main` mirrors upstream), and "Report
//! an Issue…" is gone: the fork has no issue tracker, and DSPV Cut problems go to DSPV directly
//! (Help ▸ Reveal Log Files…). `dspv_cut_help_and_about` below keeps upstream's name and links out.

use std::sync::Arc;

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::Prompt;
use craft::ui::layout_components::Row;
use craft::ui::runtime::commands::{ClipItem, ClipboardHandle};
use craft::ui::runtime::open::{OpenRequest, request_open, run as run_open};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::SelectableText;

/// The public fork DSPV Cut is built from.
pub const REPO: &str = "https://github.com/dspvmedia/dspv-cut";
/// The fork's branch DSPV Cut is built from.
pub const BRANCH: &str = "dspv/nlog-transform";
/// DSPV Cut's source code: the fork at that branch.
pub const GITHUB: &str = "https://github.com/dspvmedia/dspv-cut/tree/dspv/nlog-transform";

/// (command id, label, url) for every link, in menu order.
pub const ALL: [(&str, &str, &str); 1] = [("help.github", "DSPV Cut on GitHub", GITHUB)];

/// The Lined Script guide, which the Lined Script's help opens: the fork's copy (`doc("lined-script.md")`).
pub const LINED_SCRIPT_HELP: &str = "https://github.com/dspvmedia/dspv-cut/blob/dspv/nlog-transform/docs/lined-script.md";

/// A page of the editor's documentation (`docs/` on that branch), e.g. `"project-files.md#settings"`.
pub fn doc(page: &str) -> String {
    format!("{REPO}/blob/{BRANCH}/docs/{page}")
}

/// A link the web browser couldn't open (`ui.failedLink`): the address and the reason.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FailedLink {
    pub url: String,
    pub error: String,
}

/// The URL a `help.*` link command opens.
pub fn url_for(command: &str) -> Option<&'static str> {
    ALL.iter().find(|(id, _, _)| *id == command).map(|(_, _, u)| *u)
}

/// What a Help menu item does, shown when the pointer rests on it: just the address a link opens
/// in the web browser, or what an item that stays inside DSPV Cut does.
pub fn menu_hint(command: &str) -> Option<String> {
    let url = if command == "help.filmcraftHelp" { Some(crate::panels::keyboard::HELP_URL) } else { url_for(command) };
    if let Some(url) = url {
        return Some(url.to_string());
    }
    Some(
        match command {
            "help.revealLogFiles" => tl!("Saves this session's log and shows it in your file manager."),
            "help.systemCompatibilityReport" => tl!("Shows a report on this computer."),
            "app.about" => tl!("Shows the version, source code link and credits in a DSPV Cut window."),
            // DSPV patch: updates come from DSPV Hub, so the command no longer looks for upstream's releases
            "app.checkForUpdates" => tl!("Says where updates come from: DSPV Hub (Apps)."),
            _ => return None,
        }
        .to_string(),
    )
}

/// Open `url` in the system browser (a new tab on the web). The request joins the frame's open
/// requests (`FrameOutput::opened`), which [`drain_open_requests`] runs at the start of the next
/// frame, which this asks for at once; a browser that can't be opened then shows the address until it is closed
/// ([`show_failed`]), so the click is never silently lost. `_app` takes no part: the failure
/// reaches it through the drain.
pub fn open(_app: &mut crate::FilmcraftApp, ctx: &egui::Context, url: &str) {
    request_open(ctx, OpenRequest::url(url, true));
    ctx.request_repaint();
}

/// Once per frame from `framework::before_input`, with the `opened` and `open_failures` of the
/// frame output it took: runs each request, in order, through the one runner `open::run`, then
/// routes the failures (URL failures to the failed-link dialog, file and reveal failures to the
/// status). The lists belong to the frame that took them, so a second pass of a frame runs nothing
/// twice.
pub(crate) fn drain_open_requests(app: &mut crate::FilmcraftApp, ctx: &egui::Context, opened: Vec<OpenRequest>, failures: Vec<(OpenRequest, String)>) {
    for request in opened {
        if let Err(error) = run_open(ctx, &request) {
            route_failures(app, vec![(request, error)]);
        }
    }
    // A `Reveal` worker reports a late failure into `open_failures` (`open::run`).
    route_failures(app, failures);
}

/// Hands each failed request to the user: a URL to the failed-link dialog with the reason, a file
/// or a folder to reveal to the status line.
fn route_failures(app: &mut crate::FilmcraftApp, failures: Vec<(OpenRequest, String)>) {
    for (request, error) in failures {
        match request {
            OpenRequest::Url { url, .. } => {
                log::warn!("can't open {url} in the browser: {error}");
                // the click said it opened the link before the browser was asked: that is withdrawn
                if app.ui.status == tlf!("Opened {url}", url = url.as_str()) {
                    app.ui.status.clear();
                }
                app.ui.failed_link = Some(FailedLink { url, error });
            }
            OpenRequest::File(path) => {
                log::warn!("can't open {}: {error}", path.display());
                app.ui.status = tlf!("Couldn't open {path}: {error}", path = path.display(), error);
            }
            OpenRequest::Reveal(path) => {
                log::warn!("can't show {} in the file manager: {error}", path.display());
                app.ui.status = tlf!("Couldn't show {path} in the file manager: {error}", path = path.display(), error);
            }
            _ => app.ui.status = error,
        }
    }
}

/// The dialog for a link the browser couldn't open: the reason, then the address in a read-only field you can select
/// from, with Copy. It stays until Close or Escape, so the address is still there
/// after switching to another window. Automation keys: `failedLink`, `failedLink.url`,
/// `failedLink.copy`, `failedLink.close`.
pub fn show_failed(app: &mut crate::FilmcraftApp, ui: &mut egui::Ui) {
    let Some(link) = app.ui.failed_link.clone() else { return };
    let url = link.url.as_str();
    let mut still_open = true;
    // The reason comes first, then what to do, as production read: the instruction is the message when there is no
    // reason, else a paragraph under it.
    let instruction = tl!("Open this address in your browser yourself:");
    let prompt = if link.error.is_empty() {
        Prompt::new(tl!("Couldn't open your web browser"), instruction)
    } else {
        Prompt::new(tl!("Couldn't open your web browser"), link.error.clone()).paragraph(instruction)
    };
    let prompt = prompt
        .automation_key("failedLink")
        .opened(Bind::bound(&mut still_open))
        .extras(move |ui| {
            Row::new().show(ui, |ui, _| {
                // The whole address, selectable and wrapping where it runs long, as production showed it; Copy beside it.
                let _ = SelectableText::new(tl!("Link address"), url).multiline().automation_key("failedLink.url").show(ui);
                if Button::new(tl!("Copy")).automation_key("failedLink.copy").show(ui).clicked() {
                    ClipboardHandle::of(ui.ctx()).put(&[ClipItem::Text(Arc::from(url))]);
                }
            });
        })
        .answers([FooterButton::new(tl!("Close"), DialogRole::Cancel).key("close")]);
    // Production's was one of its small dialogs, not a message box: the bold title centred on its title bar.
    let shown = craft::ui::runtime::env::with_env(ui, crate::panels::dialogs::small_window, |ui| prompt.show(ui));
    // Close, Escape and the close action all answer or close; any other frame keeps the dialog.
    if shown.picked.is_some() || shown.closed.is_some() || !still_open {
        app.ui.failed_link = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_repository_scheme() {
        assert_eq!(GITHUB, format!("{REPO}/tree/{BRANCH}"));
        assert_eq!(doc("keyboard.md"), format!("{REPO}/blob/{BRANCH}/docs/keyboard.md"));
        assert!(ALL.iter().all(|(id, _, u)| id.starts_with("help.") && u.starts_with("https://")));
        assert_eq!(url_for("help.github"), Some(GITHUB));
        assert_eq!(url_for("help.discord"), None);
        assert_eq!(url_for("help.reportIssue"), None, "the fork has no issue tracker");
        assert_eq!(url_for("help.nope"), None);
        assert_eq!(LINED_SCRIPT_HELP, doc("lined-script.md"));
    }

    /// DSPV fork (licence audit 2026-10-22): no shipped source or catalog may link or name the ArtCraft
    /// community again. Upstream syncs bring these back (Help menu, native app menu, header button,
    /// About, Home), so this fails the merge instead. Comments may say what upstream does; the plain
    /// "Based on FilmCraft by the ArtCraft team" credit in About is allowed.
    #[test]
    fn no_artcraft_community_links() {
        // split so this file does not match itself
        let banned = [
            concat!("discord.gg/", "artcraft"),
            concat!("getart", "craft.com"),
            concat!("ArtCraft ", "Discord"),
            concat!("ArtCraft ", "Website"),
            concat!("ArtCraft ", "family"),
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = vec![root.join("src"), root.join("../../apps/filmcraft/src")];
        let (mut seen, mut bad) = (0, Vec::new());
        while let Some(d) = dirs.pop() {
            for entry in std::fs::read_dir(&d).unwrap_or_else(|e| panic!("{}: {e}", d.display())).flatten() {
                let p = entry.path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
                if ext != "rs" && ext != "tsv" {
                    continue;
                }
                seen += 1;
                let text = std::fs::read_to_string(&p).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let t = line.trim_start();
                    let hit = if ext == "tsv" {
                        // a catalog entry (not a # comment) that names ArtCraft at all
                        !t.starts_with('#') && line.to_lowercase().contains("artcraft")
                    } else {
                        !t.starts_with("//") && banned.iter().any(|b| line.contains(b))
                    };
                    if hit {
                        bad.push(format!("{}:{}: {}", p.display(), n + 1, line.trim()));
                    }
                }
            }
        }
        assert!(seen > 50, "only {seen} files scanned");
        assert!(bad.is_empty(), "ArtCraft community links or names are back:\n{}", bad.join("\n"));
        assert!(ALL.iter().all(|(_, label, url)| !label.contains("ArtCraft") && !url.contains("artcraft")), "{ALL:?}");
    }

    /// DSPV fork: Help, About and Quit say DSPV Cut, and every Help link goes to the public fork
    /// DSPV Cut is built from, never upstream's repository, issue tracker or docs. Upstream syncs
    /// bring their name and links back, so this fails the merge instead. The command ids stay
    /// upstream's (`help.filmcraftHelp`, …): shortcuts, presets and the control protocol key on them.
    #[test]
    fn dspv_cut_help_and_about() {
        for url in [GITHUB, LINED_SCRIPT_HELP, crate::panels::keyboard::HELP_URL, doc("project-files.md").as_str()] {
            assert!(url.starts_with(REPO), "{url} is not the fork");
        }
        let help = crate::menus::UI_COMMANDS.iter().chain(crate::panels::keyboard::COMMANDS);
        let named: Vec<_> = help.filter(|c| c.menu.first() == Some(&"Help") || c.id == "app.quit").collect();
        assert!(named.len() >= 6, "{:?}", named.iter().map(|c| c.id).collect::<Vec<_>>());
        for c in named {
            assert!(!c.label.contains("FilmCraft"), "{} is labelled {:?}", c.id, c.label);
            assert!(c.id != "help.reportIssue", "the fork has no issue tracker");
        }
        assert!(ALL.iter().all(|(_, label, url)| !label.contains("FilmCraft") && url.starts_with(REPO)), "{ALL:?}");
        // every label of the menu bar, the macOS app menu's About, Hide and Quit included (`menu_model`)
        fn labels(nodes: &[craft::menu::Node], out: &mut Vec<String>) {
            for node in nodes {
                match node {
                    craft::menu::Node::Item(item) => out.push(item.label.clone()),
                    craft::menu::Node::Submenu { label, children, .. } => {
                        out.push(label.clone());
                        labels(children, out);
                    }
                    _ => {}
                }
            }
        }
        let bar = crate::menu_model::build(&crate::FilmcraftApp::new(filmcraft_engine::Session::default(), &egui::Context::default()));
        let mut all = Vec::new();
        for menu in &bar.menus {
            all.push(menu.title.clone());
            labels(&menu.children, &mut all);
        }
        // "FilmCraft Project" names the file format (`.fcproj`), as the Save dialog's filter does, not the app
        let named: Vec<_> = all.iter().filter(|l| l.replace("FilmCraft Project", "").contains("FilmCraft") || l.contains("ArtCraft")).collect();
        assert!(named.is_empty(), "the menus still say FilmCraft or ArtCraft: {named:?}");
        // About: the dialog names DSPV Cut; FilmCraft appears only in the credit.
        let info = crate::panels::about::info();
        let about = format!("{info:?}");
        assert!(about.contains("DSPV Cut"), "{about}");
        let code = include_str!("panels/about.rs").lines().filter(|l| !l.trim_start().starts_with("//"));
        let named: Vec<_> = code.filter(|l| l.contains("FilmCraft") && !l.contains("Based on FilmCraft by the ArtCraft team")).collect();
        assert!(named.is_empty(), "About still says FilmCraft: {named:?}");
    }

    type Dialog<'a> = egui_kittest::Harness<'a, crate::FilmcraftApp>;

    #[derive(Clone, Default)]
    struct SharedClipboard(Arc<std::sync::Mutex<craft::platform::clipboard::MemoryClipboard>>);

    impl craft::platform::clipboard::ClipboardBackend for SharedClipboard {
        fn write(&mut self, flavors: &[craft::platform::clipboard::Flavor]) -> Result<usize, craft::platform::clipboard::ClipboardError> {
            self.0.lock().unwrap().write(flavors)
        }
        fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<craft::platform::clipboard::Flavor>, craft::platform::clipboard::ClipboardError> {
            self.0.lock().unwrap().read(mimes, limit)
        }
        fn read_image(&mut self, limit: u64) -> Result<Option<craft::platform::clipboard::ClipboardImage>, craft::platform::clipboard::ClipboardError> {
            self.0.lock().unwrap().read_image(limit)
        }
        fn read_files(&mut self, limit: usize) -> Result<Option<Vec<std::path::PathBuf>>, craft::platform::clipboard::ClipboardError> {
            self.0.lock().unwrap().read_files(limit)
        }
        fn has(&mut self, mimes: &[&str]) -> bool {
            self.0.lock().unwrap().has(mimes)
        }
    }

    /// A harness that draws only the failed-link dialog, on a context with the runtime and its
    /// in-memory clipboard (`HostServices::headless`).
    fn dialog<'a>(clipboard: SharedClipboard) -> Dialog<'a> {
        let app = crate::FilmcraftApp::new(filmcraft_engine::Session::default(), &egui::Context::default());
        let mut harness =
            egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)).build_ui_state(|ui, app: &mut crate::FilmcraftApp| show_failed(app, ui), app);
        let mut services = crate::framework::HostServices::headless();
        services.clipboard = craft::platform::clipboard::Clipboard::new(clipboard);
        crate::framework::install_headless_with(&harness.ctx, Arc::new(craft::window::system::NoWindows), services);
        harness.ctx.global_style_mut(|style| style.animation_time = 0.0);
        passes(&mut harness, 1);
        harness
    }

    /// Runs `n` frames, each after the runtime's input hook, as the app's `raw_input_hook` does.
    fn passes(harness: &mut Dialog<'_>, n: usize) {
        for _ in 0..n {
            let ctx = harness.ctx.clone();
            crate::framework::before_input(&ctx, harness.state_mut());
            harness.step();
        }
    }

    /// The node the dialog keys `key`, if it is shown.
    fn node<'t>(harness: &'t Dialog<'_>, key: &'static str) -> Option<egui_kittest::Node<'t>> {
        use egui_kittest::kittest::Queryable as _;
        harness.query_by(move |node| node.author_id() == Some(key))
    }

    /// Hands the dialog a browser failure for `url`, as the open-request drain does.
    fn fail(harness: &mut Dialog<'_>, url: &str) {
        route_failures(harness.state_mut(), vec![(OpenRequest::url(url, true), "no browser".into())]);
        passes(harness, 3);
    }

    /// The failed-link dialog shows the address until it is closed, and Copy copies it.
    #[test]
    fn failed_link_dialog_keeps_the_address_until_closed() {
        let clipboard = SharedClipboard::default();
        let mut harness = dialog(clipboard.clone());
        assert!(node(&harness, "failedLink").is_none(), "no dialog without a failed link");
        fail(&mut harness, GITHUB);
        assert_eq!(node(&harness, "failedLink.url").and_then(|n| n.value()).as_deref(), Some(GITHUB), "address shown");

        node(&harness, "failedLink.copy").expect("Copy button").click();
        passes(&mut harness, 3);
        let copied = craft::platform::clipboard::Clipboard::new(clipboard).read_text().ok().flatten();
        assert_eq!(copied.as_deref(), Some(GITHUB));

        // Other frames (another window in front) don't close it; Close does.
        passes(&mut harness, 3);
        assert!(harness.state().ui.failed_link.is_some());
        assert!(node(&harness, "failedLink.url").is_some());
        node(&harness, "failedLink.close").expect("Close button").click();
        passes(&mut harness, 3);
        assert_eq!(harness.state().ui.failed_link, None);
        assert!(node(&harness, "failedLink").is_none());

        // Escape closes it too.
        fail(&mut harness, GITHUB);
        assert!(harness.state().ui.failed_link.is_some());
        harness.key_press(egui::Key::Escape);
        passes(&mut harness, 3);
        assert_eq!(harness.state().ui.failed_link, None);
    }

    /// A browser failure goes to the failed-link dialog with its reason; a file or folder that
    /// can't be opened or shown goes to the status line; never both.
    #[test]
    fn an_open_failure_reaches_the_failed_link_or_the_status() {
        let mut app = crate::FilmcraftApp::new(filmcraft_engine::Session::default(), &egui::Context::default());
        let status = app.ui.status.clone();
        route_failures(&mut app, vec![(OpenRequest::url(GITHUB, true), "no browser".to_string())]);
        assert_eq!(app.ui.failed_link, Some(FailedLink { url: GITHUB.into(), error: "no browser".into() }));
        assert_eq!(app.ui.status, status, "a link failure leaves the status alone");

        for request in [OpenRequest::File("/tmp/cut.mp4".into()), OpenRequest::Reveal("/tmp/renders".into())] {
            app.ui.failed_link = None;
            app.ui.status = status.clone();
            route_failures(&mut app, vec![(request.clone(), "permission denied".to_string())]);
            assert!(app.ui.status.contains("permission denied"), "{request:?}: {}", app.ui.status);
            assert_eq!(app.ui.failed_link, None, "{request:?} opens no failed-link dialog");
        }
    }

    #[test]
    fn help_menu_items_say_where_they_go() {
        use craft::menu::{MenuRole, Node};
        /// The (command id, tooltip) of every item under `nodes`, submenus included.
        fn items(nodes: &[Node], out: &mut Vec<(String, Option<String>)>) {
            for node in nodes {
                match node {
                    Node::Item(item) => out.push((item.command.id.clone(), item.tooltip.clone())),
                    Node::Submenu { children, .. } => items(children, out),
                    _ => {}
                }
            }
        }
        let bar = crate::menu_model::build(&crate::FilmcraftApp::new(filmcraft_engine::Session::default(), &egui::Context::default()));
        let help = bar.menus.iter().find(|menu| menu.role == MenuRole::Help).expect("a Help menu");
        let mut rows = Vec::new();
        items(&help.children, &mut rows);
        assert!(rows.len() >= ALL.len() + 3, "{rows:?}");
        // Links show just their address; the other Help rows say what they do instead.
        for (id, _, url) in ALL {
            assert!(rows.iter().any(|(row, tip)| row == id && tip.as_deref() == Some(url)), "{id} in {rows:?}");
        }
        for (id, tip) in &rows {
            let tip = tip.as_deref().unwrap_or_else(|| panic!("{id} has no hover hint"));
            let link = url_for(id).is_some() || id == "help.filmcraftHelp";
            assert_eq!(tip.starts_with("https://"), link, "{id}: {tip}");
        }
        assert_eq!(menu_hint("edit.undo"), None);
    }
}
