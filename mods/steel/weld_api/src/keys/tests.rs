//! Keys: registration, the payload, and each player's states (client.md 8d, bugs K1, K2, K5, K6, K7).

use std::collections::HashMap;

use steel_registry::Registry;
use uuid::Uuid;

use super::Event::{Held, Pressed, Released};
use super::{KeyState, MAX_QUEUED, changes, read_key, received, valid_key};

#[test]
fn keys_register_with_a_name_and_a_default() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "gems";
    let a = reg.key("show_time").name("Show polishing time").default_key("key.keyboard.k").on_pressed(|_| {}).register();
    let b = reg.key("dash_now").register();
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    assert_eq!((a.0, b.0), (Some(0), Some(1)));
    let k = &reg.out.keys;
    assert_eq!((k[0].id.to_string().as_str(), k[0].name.as_str(), k[0].default.as_str()), ("gems:show_time", "Show polishing time", "key.keyboard.k"));
    assert_eq!((k[1].name.as_str(), k[1].default.as_str()), ("Dash now", "key.keyboard.unknown"), "made from the id; unbound");
}

#[test]
fn keys_that_cant_be_bound_are_refused() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "gems";
    let _ = reg.key("Bad").register();
    let _ = reg.key("nameless").name(" ").register();
    let _ = reg.key("odd").default_key("k").register();
    let _ = reg.key("twice").register();
    let _ = reg.key("twice").register();
    let _ = reg.key("often").on_held(0, |_| {}).register();
    let errors = reg.errors.join("\n");
    for expected in [
        "key \"Bad\": is not a valid name",
        "key \"nameless\": name: \" \" is not 1 to 64 characters",
        "key \"odd\": default_key: \"k\" is not a key name",
        "key \"twice\": is registered twice",
        "key \"often\": on_held: every 0 ticks is not 1 to 1200",
    ] {
        assert!(errors.contains(expected), "missing \"{expected}\" in:\n{errors}");
    }
}

/// Bug K5: only names vanilla knows.
#[test]
fn key_names_are_vanillas() {
    for good in ["key.keyboard.k", "key.keyboard.7", "key.keyboard.f12", "key.keyboard.left.shift", "key.keyboard.keypad.3", "key.mouse.middle", "key.mouse.5", "key.keyboard.unknown"] {
        assert!(valid_key(good), "{good}");
    }
    for bad in ["k", "key.keyboard.K", "key.keyboard.f26", "key.keyboard.shift", "key.mouse.9", "key.keyboard.kk", "key.mouse.left.click"] {
        assert!(!valid_key(bad), "{bad}");
    }
}

/// Bug K2: read strictly.
#[test]
fn key_payloads_are_read_strictly() {
    assert_eq!(read_key(&[3, 1]), Some((3, true)));
    assert_eq!(read_key(&[0xAC, 0x02, 0]), Some((300, false)));
    assert_eq!(read_key(&[3, 2]), None, "not 0 or 1");
    assert_eq!(read_key(&[3]), None, "cut short");
    assert_eq!(read_key(&[3, 1, 0]), None, "trailing bytes");
    assert_eq!(read_key(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 1]), None, "negative index");
}

/// Bugs K1, K6, K7: an unchanged state is ignored, one change per key per tick, a release never lost.
#[test]
fn a_key_changes_at_most_once_a_tick_and_ends_in_its_latest_state() {
    let mut k = KeyState::default();
    k.push(false);
    assert_eq!(k.next(), None, "a release of a key not held changes nothing");
    k.push(true);
    k.push(true);
    k.push(false);
    assert_eq!((k.next(), k.next(), k.next()), (Some(true), Some(false), None), "a tap in one bunch is a press, then a release");

    for _ in 0..50 {
        k.push(true);
        k.push(false);
    }
    assert!(k.queued.len() <= MAX_QUEUED, "a flood can't queue up hooks");
    assert_eq!(k.queued.back(), Some(&false), "the release that came last is kept");
    while k.next().is_some() {}
    assert!(!k.held);
}

#[test]
fn each_tick_runs_one_change_per_key_and_death_lets_go() {
    let mut all = HashMap::new();
    let p = Uuid::from_u128(1);
    received(&mut all, p, 0, true);
    received(&mut all, p, 0, false);
    received(&mut all, p, 2, true);
    assert_eq!(changes(&mut all, p, false), [(0, Pressed), (2, Pressed)]);
    assert_eq!(changes(&mut all, p, false), [(0, Released), (2, Held(1))]);
    assert_eq!(changes(&mut all, p, false), [(2, Held(2))], "on_held counts the ticks since the press");
    assert_eq!(changes(&mut all, p, true), [(2, Released)], "a held key is released at death");
    assert!(all.is_empty(), "nothing held or waiting: the player is forgotten");
    assert_eq!(changes(&mut all, Uuid::from_u128(2), false), [], "a player with no keys");
}
