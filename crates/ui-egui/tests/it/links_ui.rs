//! Headless UI test of the project links: Help menu commands, the About dialog and the Home (Import)
//! screen, and (DSPV fork) that none of them, nor the header, links the ArtCraft community.
//!
//! Set `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` to also render the window offscreen with wgpu and write
//! `links-*.png` there; without it no GPU is needed.

use crate::support::{Drive, Launch, builder, demo_session, driver, save_snapshot, with_snapshots};
use filmcraft_ui_egui::links;
use serde_json::json;

driver!(Driver);

impl Driver {
    fn demo() -> Self {
        Self::open(demo_session(), with_snapshots(builder()))
    }
    fn snapshot(&mut self, name: &str) {
        save_snapshot(self, 2, &format!("links-{name}.png"));
    }
}

#[test]
fn project_links_everywhere_and_no_artcraft_community() {
    let mut d = Driver::demo();
    // Help menu: every link is a command that reports the URL it opened.
    for (id, _, url) in links::ALL {
        let r = d.ok("engine.execute", json!({"command": id, "params": {}}));
        assert_eq!(r["url"], json!(url), "{id}");
    }
    // Help menu rows (the menu model): each link row says the address it opens.
    let menu = d.ok("ui.menu.list", json!({}));
    let rows = menu.as_array().expect("the menu rows");
    for (id, _, url) in links::ALL {
        let row = rows.iter().find(|row| row["id"] == id).unwrap_or_else(|| panic!("Help menu lists {id}"));
        assert_eq!(row["tooltip"], json!(url), "{id}'s row says its own address");
    }
    // DSPV fork (licence audit 2026-10-22): a modified version may not present itself as part of the
    // ArtCraft community, so no menu, button or screen links the ArtCraft Discord or website.
    let no_artcraft = |what: &str, text: &str| {
        let lower = text.to_lowercase();
        for banned in ["artcraft discord", "artcraft website", "discord.gg", "getartcraft", "help.discord", "help.website", "help.appPage"] {
            assert!(!lower.contains(&banned.to_lowercase()), "{what} still has {banned:?}: {text}");
        }
    };
    no_artcraft("the menus", &menu.to_string());
    // Header: no Discord button.
    assert!(d.ids("header.discord").is_empty(), "the header has no Discord button");
    no_artcraft("the header", &d.ok("ui.elements", json!({"prefix": "header."})).to_string());
    d.snapshot("header");
    // About dialog (the framework's): DSPV fork, the source code link only, read from its access tree by its
    // visible label; none of upstream's ArtCraft Discord, website, app page or issue links.
    d.ok("engine.execute", json!({"command": "app.about", "params": {}}));
    d.frames(3);
    {
        use egui_kittest::kittest::Queryable as _;
        d.harness.query_by_label("Source code on GitHub").unwrap_or_else(|| panic!("About lists the source code")).click();
        crate::support::step(&mut d.harness, |_| {});
        let output = craft::ui::runtime::frame::take_output(&d.harness.ctx);
        assert!(
            output.opened.iter().any(|request| matches!(request, craft::ui::runtime::open::OpenRequest::Url { url: target, .. } if target == links::GITHUB)),
            "Source code on GitHub opens {}",
            links::GITHUB
        );
        for label in ["Join the ArtCraft Discord", "getartcraft.com", "FilmCraft on getartcraft.com", "Report an issue"] {
            assert!(d.harness.query_by_label(label).is_none(), "About no longer lists {label}");
        }
    }
    no_artcraft("the About dialog", &d.ok("ui.elements", json!({"prefix": "about."})).to_string());
    d.snapshot("about");
    d.ok("ui.key", json!({"key": "Escape"}));
    d.frames(3);
    assert!(d.harness.state().dialog.is_none(), "Escape closes About");
    // Home: DSPV fork, the source code link only, labelled as itself (upstream's community footer led with "Join us on
    // Discord").
    d.ok("engine.execute", json!({"command": "mode.home", "params": {}}));
    d.frames(3);
    assert_eq!(d.ids("home.link."), vec!["home.link.github".to_string()]);
    let home = d.ok("ui.elements", json!({"prefix": "home.link."}));
    no_artcraft("the Home screen", &home.to_string());
    d.snapshot("home");
}
