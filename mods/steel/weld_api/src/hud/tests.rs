//! HUD templates and values (client.md 8d, bugs H3, H5).

use std::collections::HashMap;

use steel_registry::Registry;
use uuid::Uuid;

use super::{Anchor, HudKind, Value, payload, update};

#[test]
fn templates_register_in_order_with_their_place() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "gems";
    let bar = reg.hud("polish_bar").bar("gems:hud/polish_bar").at(Anchor::TopCenter, 0, 20).register();
    let note = reg.hud("polish_note").text(64).at(Anchor::BottomCenter, 0, -60).register();
    let icon = reg.hud("gem").icon("minecraft:hud/heart/full").register();
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    assert_eq!((bar.0, note.0, icon.0), (Some(0), Some(1), Some(2)));
    let h = &reg.out.huds;
    assert_eq!(h[0].layout.id.to_string(), "gems:polish_bar");
    assert_eq!(h[0].layout.kind, HudKind::Bar { sprite: "gems:hud/polish_bar".parse().unwrap() });
    assert_eq!((h[1].layout.anchor, h[1].layout.x, h[1].layout.y), (Anchor::BottomCenter, 0, -60));
    assert_eq!(h[1].layout.kind, HudKind::Text { max_chars: 64 });
    assert_eq!(h[2].layout.anchor, Anchor::TopLeft, "the default anchor");
}

#[test]
fn templates_that_cant_be_drawn_are_refused() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "gems";
    let _ = reg.hud("nothing").register();
    let _ = reg.hud("both").bar("gems:a").text(10).register();
    let _ = reg.hud("long").text(0).register();
    let _ = reg.hud("far").icon("gems:a").at(Anchor::Center, 5000, 0).register();
    let _ = reg.hud("Bad Name").icon("gems:a").register();
    let _ = reg.hud("bad_sprite").bar("Not A Sprite").register();
    let _ = reg.hud("twice").icon("gems:a").register();
    let _ = reg.hud("twice").icon("gems:a").register();
    let errors = reg.errors.join("\n");
    for expected in [
        "hud \"nothing\": needs `bar`, `text` or `icon`",
        "hud \"both\": is a bar, a text or an icon, not two of them",
        "hud \"long\": text: 0 characters is not 1 to 256",
        "hud \"far\": at: 5000, 0 is more than 4096 pixels from its anchor",
        "hud \"Bad Name\": is not a valid name",
        "hud \"bad_sprite\": bar: \"Not A Sprite\" is not a sprite name",
        "hud \"twice\": is registered twice",
    ] {
        assert!(errors.contains(expected), "missing \"{expected}\" in:\n{errors}");
    }
    assert_eq!(reg.out.huds.len(), 1, "only the first \"twice\"");
}

/// The payload as Weld Client reads it (bug H3 is the client's strict reading of this).
#[test]
fn payloads_are_an_index_then_what_changed() {
    assert_eq!(payload(3, None), [3, 0]);
    assert_eq!(payload(300, Some(&Value::Shown)), [0xAC, 0x02, 3]);
    assert_eq!(payload(1, Some(&Value::Bar(0.5))), [&[1, 1][..], &0.5f32.to_be_bytes()].concat());
    assert_eq!(payload(0, Some(&Value::Text("Hi".into()))), [0, 2, 2, b'H', b'i']);
}

/// Only changes are sent; values outlive a leave, so a relog gets them again (bug H5).
#[test]
fn only_changes_are_sent_and_values_are_kept_for_a_relog() {
    let mut all = HashMap::new();
    let p = Uuid::from_u128(1);
    assert!(update(&mut all, p, 0, Some(&Value::Bar(0.25))));
    assert!(!update(&mut all, p, 0, Some(&Value::Bar(0.25))), "the same value isn't sent again");
    assert!(update(&mut all, p, 0, Some(&Value::Bar(0.5))));
    assert!(!update(&mut all, p, 1, None), "hiding a hidden element sends nothing");
    assert!(update(&mut all, p, 1, Some(&Value::Text("Polishing".into()))));
    assert!(update(&mut all, p, 1, None));
    assert!(update(&mut all, Uuid::from_u128(2), 0, Some(&Value::Bar(0.25))), "each player has their own");
    assert_eq!(all[&p].get(&0), Some(&Value::Bar(0.5)), "what `resend` sends at the next join");
    assert_eq!(all[&p].len(), 1);
}
