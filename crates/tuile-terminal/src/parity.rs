// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The viewers' shared menu against the terminal.
//!
//! macOS, a page and the phones draw their menus from one table. The terminal
//! has keys instead, so each entry of that table is held here to be one of
//! two things: offered by a key ([`OFFERED`]), or a gap that is named
//! ([`GAPS`]). An entry added to the menu and said nothing of here fails the
//! test; so does a gap that no longer is one.

use crate::input::{Gesture, BINDINGS};
use tuile_viewer::offscreen::{shared_menu, ImageryChoice, TilesetChoice};

/// The entries the terminal offers, by title, and the gesture that does it.
const OFFERED: &[(&str, Gesture)] = &[
    ("North Up", Gesture::Key('n')),
    ("Next Layer", Gesture::Key('i')),
    // A layer or a tileset is a line of its panel.
    (LAYER, Gesture::Layers),
    (TILESET, Gesture::Tilesets),
    ("Save Snapshot", Gesture::Capture),
    ("Procedural Sea", Gesture::Sea),
    // The window's four views, as text, and its line.
    ("Budget Window", Gesture::Budget),
    ("Budget Window: Tables", Gesture::Budget),
    ("Budget Line", Gesture::Budget),
];

/// The entries the terminal does not offer yet.
const GAPS: &[&str] = &[
    "Lighting",
    "Wireframe",
    "Freeze Selection",
    "Diagnostic View: Normal",
    "Diagnostic View: Unlit",
    "Diagnostic View: Coverage",
    "Diagnostic View: Geometry",
    "Diagnostic View: Levels",
    "Diagnostic View: Lag",
    "Diagnostic View: Cap",
    "Diagnostic View: Sea",
    "Diagnostic View: Shadows",
    "Next Diagnostic View",
    "Record Session",
    "Centre on Current Location",
    "Copy Link to This View",
    "Go to Copied Link",
    "Compress Imagery",
    "A Quarter of an Hour Back",
    "A Quarter of an Hour On",
    "An Hour Back",
    "An Hour On",
    "Slower",
    "Faster",
    "Pause",
    "Now, in Real Time",
    "Budget Window: Cumulative",
    "Budget Window: Levels With an Issue",
    "Budget Window: Preload Reservoir",
    "Budget Window: Sum From Now",
    "Specification of the Context",
    "Diagnostic: Force Interactive",
    "Diagnostic: Force FPV",
    "Diagnostic: Force Known Path",
];

const LAYER: &str = "a layer";
const TILESET: &str = "a tileset";

/// **Every entry of the shared menu is offered by a key, or is a named
/// gap** — one of the two, and each still in the menu.
#[test]
fn every_shared_entry_is_offered_or_a_named_gap() {
    let layers = [
        ImageryChoice::new("layer", LAYER, 1, ""),
        ImageryChoice::new("other", LAYER, 2, ""),
    ];
    let menu = shared_menu(&layers, &[TilesetChoice::new(TILESET, 3)]);
    let entries: Vec<String> = menu.into_iter().flat_map(|(_, titles)| titles).collect();
    for entry in &entries {
        let offered = OFFERED.iter().any(|(title, _)| title == entry);
        let gap = GAPS.contains(&entry.as_str());
        assert!(offered != gap, "{entry}: offered {offered}, a gap {gap}");
    }
    for title in OFFERED.iter().map(|(title, _)| title).chain(GAPS) {
        assert!(entries.iter().any(|entry| entry == title), "{title}");
    }
    for (title, gesture) in OFFERED {
        let bound = BINDINGS.iter().any(|binding| binding.gesture == *gesture);
        assert!(bound, "{title}: no key does {gesture:?}");
    }
}
