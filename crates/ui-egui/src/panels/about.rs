//! Help ▸ About DSPV Cut: the framework's About dialog over DSPV Cut's name, version, the fork's source link and the
//! contributor and model credits of FilmCraft baked in at build time (`build.rs`). The dialog opens its own links
//! (`Cx::open_url`); its automation ids are `AboutDialog`'s.
//!
//! DSPV fork (licence audit 2026-10-22): the DSPV logo in place of the ArtCraft wordmark, a plain "Based on FilmCraft by
//! the ArtCraft team" credit, and none of upstream's ArtCraft Discord, website and issue links: the ArtCraft brand terms
//! do not let a modified version present itself as part of the ArtCraft community.

use std::sync::LazyLock;

use craft::behavior::IconId;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{AboutColumn, AboutDialog, AboutImage, AboutInfo, AboutLayout, AboutLink, Contributor, Credits, ModelCredit};

use crate::FilmcraftApp;
use crate::links;

/// A contributor row of the generated table: commit stats and, only when that person chose them
/// in a verified people.toml entry, their names. An empty `first_commit` is a contributor with
/// pull requests but no commits.
struct Row {
    login: &'static str,
    display_name: Option<&'static str>,
    real_name: Option<&'static str>,
    prs: u64,
    commits: u64,
    lines_added: u64,
    lines_deleted: u64,
    binary_added: u64,
    binary_deleted: u64,
    first_commit: &'static str,
    last_commit: &'static str,
}

/// A model row of the generated table: the work credited to one AI model version.
struct ModelRow {
    company: &'static str,
    model: &'static str,
    version: &'static str,
    commits: u64,
    lines_added: u64,
    lines_deleted: u64,
}

// `TOTAL_COMMITS`, `CONTRIBUTORS: &[Row]` and `MODELS: &[ModelRow]`, written by `build.rs`.
include!(concat!(env!("OUT_DIR"), "/credits.rs"));

/// The credits tables, mapped from the generated rows once.
static CREDITS: LazyLock<Credits> = LazyLock::new(|| {
    let contributors: Vec<Contributor> = CONTRIBUTORS
        .iter()
        .map(|row| {
            let mut contributor = Contributor::new(row.login)
                .profile(format!("https://github.com/{}", row.login))
                .counts(row.prs, row.commits)
                .lines(row.lines_added, row.lines_deleted)
                .binary(row.binary_added, row.binary_deleted)
                .active(row.first_commit, row.last_commit);
            if let Some(name) = row.display_name {
                contributor = contributor.display_name(name);
            }
            if let Some(name) = row.real_name {
                contributor = contributor.real_name(name);
            }
            contributor
        })
        .collect();
    let models: Vec<ModelCredit> =
        MODELS.iter().map(|row| ModelCredit::new(row.company, row.model, row.version).work(row.commits, row.lines_added, row.lines_deleted)).collect();
    Credits::new(contributors, models, TOTAL_COMMITS)
});

/// No contributors and no models: what the dialog shows while the control channel holds
/// `aboutCredits: "empty"`.
static NO_CREDITS: LazyLock<Credits> = LazyLock::new(Credits::default);

/// Draws the dialog while it is open; true while it stays open (OK, Enter, Escape and the close
/// box close it).
pub(crate) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui) -> bool {
    let info = info();
    let credits = if app.holds.credits_empty { &*NO_CREDITS } else { credits() };
    let mut open = true;
    let out = AboutDialog::new(&info, credits)
        // production's About: a narrow column from the start edge, the links one to a line
        .layout(AboutLayout::Column)
        .column(AboutColumn::Start)
        // the dialog opens a link itself (`Cx::open_url`'s route), as production's About did
        .open_links(true)
        .opened(Bind::bound(&mut open))
        .show(ui);
    open && out.closed.is_none()
}

/// The DSPV logo, dark ink on a light interface and light on a dark one: the one source of it, for the About dialog,
/// Home and the Import screen (DSPV: in place of the ArtCraft wordmark, `assets/dspv/`).
pub(crate) fn wordmark() -> AboutImage {
    AboutImage::svg("DSPV Media", LOGO).dark(LOGO_DARK)
}

/// [`wordmark`]'s drawings, for the places that draw an SVG themselves.
pub(crate) const LOGO: &[u8] = include_bytes!("../../../../assets/dspv/dspv-lockup.svg");
pub(crate) const LOGO_DARK: &[u8] = include_bytes!("../../../../assets/dspv/dspv-lockup-reversed.svg");

/// The name, version and links the dialog shows: the fork's source code, then the licence line. The version is the
/// editing engine's, labelled so: DSPV Cut's own release number is set by the DSPV Hub build.
pub(crate) fn info() -> AboutInfo {
    let code = || IconId::new("code");
    AboutInfo::new(
        crate::os_window::DISPLAY_NAME,
        // DSPV fork: a plain English literal on purpose, not tl!. Upstream's translated sentence ("Part of the ArtCraft
        // family") may not be shown by a modified version, and its translations are removed from the catalogs; this
        // credit stays in English until it has reviewed translations.
        "A clean-room, pure-Rust non-linear video editor. Based on FilmCraft by the ArtCraft team.".to_owned(),
        tlf!("Engine {version}", version = crate::os_window::display_version()),
    )
    .mark(wordmark())
    .links([AboutLink::new(tl!("Source code on GitHub").to_owned(), links::GITHUB).icon(code())])
    .built_with(tl!("MIT OR Apache-2.0. Fonts: Inter, Noto Serif and JetBrains Mono (SIL OFL 1.1).").to_owned())
}

/// The contributor and model credits baked in at build time.
pub(crate) fn credits() -> &'static Credits {
    &CREDITS
}
