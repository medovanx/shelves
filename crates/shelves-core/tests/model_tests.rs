//! The layout, settings and snapshot model (the tests of the C# version, plus more).

mod common;

use std::fs;

use common::TempDir;
use shelves_core::compat::DateTime;
use shelves_core::geometry::{Edge, RelBox};
use shelves_core::model::{Colors, Health, Layout, LayoutStore, Pt, Settings, ShelfModel, ShelfTab, SnapshotStore};

fn shelf(title: &str) -> ShelfModel {
    ShelfModel { title: title.into(), ..Default::default() }
}

fn with_items(items: &[&str]) -> ShelfModel {
    let mut s = ShelfModel::default();
    s.set_items(items.iter().map(|s| s.to_string()).collect());
    s
}

#[test]
fn shelve_moves_an_item_between_shelves() {
    let mut l = Layout::new();
    l.shelves.extend([shelf("A"), shelf("B")]);
    l.shelve(r"C:\D\x.txt", 0, None, None);
    l.shelve(r"C:\D\y.txt", 0, None, None);
    l.shelve(r"c:\d\X.TXT", 1, Some(0), None); // same file, other case
    assert_eq!([r"C:\D\y.txt"], l.shelves[0].items_ref());
    assert_eq!([r"c:\d\X.TXT"], l.shelves[1].items_ref());
    assert_eq!(Some(1), l.shelf_of(r"C:\D\x.txt"));
}

#[test]
fn rename_follows_the_file_and_its_home() {
    let mut l = Layout::new();
    l.shelves.push(ShelfModel::default());
    l.shelve("old", 0, None, None);
    l.home.insert("old", Pt::new(5, 6));
    assert!(l.rename("old", "new"));
    assert_eq!(["new"], l.shelves[0].items_ref());
    assert_eq!(Some(&Pt::new(5, 6)), l.home.get("new"));
    assert!(!l.home.contains_key("old"));
}

#[test]
fn portals_do_not_own_desktop_items() {
    let mut l = Layout::new();
    let mut s = ShelfModel::default();
    s.set_portal(Some(r"C:\Downloads".into()));
    s.set_items(vec!["x".into()]);
    l.shelves.push(s);
    assert_eq!(None, l.shelf_of("x"));
    assert_eq!(0, l.all_shelved().count());
}

#[test]
fn layout_round_trips_through_json() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    let mut l = Layout::new();
    let mut s = ShelfModel {
        title: "Games".into(),
        monitor: r"\\.\DISPLAY1".into(),
        rel: RelBox::new(0.1, 0.2, 0.3, 0.4),
        edge: Edge::Right,
        rolled: true,
        ..Default::default()
    };
    s.set_items(vec!["a".into(), "b".into()]);
    l.shelves.push(s);
    l.home.insert("a", Pt::new(10, 20));
    LayoutStore::save(&path, &l).unwrap();
    let back = LayoutStore::load(&path);
    assert_eq!(1, back.shelves.len());
    let s = &back.shelves[0];
    assert_eq!("Games", s.title);
    assert_eq!(Edge::Right, s.edge);
    assert!(s.rolled);
    assert_eq!(RelBox::new(0.1, 0.2, 0.3, 0.4), s.rel);
    assert_eq!(["a", "b"], s.items_ref());
    assert_eq!(Some(&Pt::new(10, 20)), back.home.get("A")); // case-insensitive after loading
}

#[test]
fn broken_files_load_as_empty() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    fs::write(&path, "{ not json").unwrap();
    assert!(LayoutStore::load(&path).shelves.is_empty());
    fs::write(&path, r#"{ "Version": 0, "Shelves": null, "Home": null }"#).unwrap();
    let l = LayoutStore::load(&path);
    assert!(l.shelves.is_empty());
    assert_eq!(Layout::CURRENT_VERSION, l.version);
    assert!(LayoutStore::load(&dir.path().join("missing.json")).shelves.is_empty());
}

#[test]
fn settings_migration_clamps_values() {
    // C# also set Language = null; a Rust string cannot be null, and a null in the file reads as ""
    // (see json_compat_tests::settings_read_like_csharp).
    let s = Settings::migrate(Settings {
        opacity: 400,
        corner_radius: -3,
        label_lines: 9,
        language: String::new(),
        version: 0,
        ..Default::default()
    });
    assert_eq!(100, s.opacity);
    assert_eq!(0, s.corner_radius);
    assert_eq!(3, s.label_lines);
    assert_eq!("", s.language);
    assert_eq!(Settings::CURRENT_VERSION, s.version);
}

#[test]
fn snapshots_rotate_only_automatic_ones() {
    let dir = TempDir::new();
    let store = SnapshotStore::new(dir.path());
    let t = DateTime::new(2026, 11, 1, 9, 0, 0).unwrap();
    store.save(&Layout::new(), "Mine", false, t).unwrap();
    for i in 0..14 {
        store.save(&Layout::new(), "Daily", true, t.add_days(f64::from(i + 1))).unwrap();
    }
    let all = store.list();
    assert_eq!(SnapshotStore::KEEP_AUTO, all.iter().filter(|x| x.1.auto).count());
    assert!(all.iter().any(|x| x.1.name == "Mine"));
    assert_eq!(t.add_days(14.0), all[0].1.time); // newest first
    assert!(!store.needs_daily(t.add_days(14.0)));
    assert!(store.needs_daily(t.add_days(15.0)));
}

#[test]
fn scrambled_when_most_shelved_items_are_gone() {
    let mut l = Layout::new();
    l.shelves.push(with_items(&["a", "b", "c", "d"]));
    let set = |items: &'static [&'static str]| move |i: &str| items.contains(&i);
    assert!(!Health::looks_scrambled(&l, set(&["a", "b", "c", "d"])));
    assert!(!Health::looks_scrambled(&l, set(&["a", "b"]))); // half: not more than half
    assert!(Health::looks_scrambled(&l, set(&["a"])));
    let mut small = Layout::new();
    small.shelves.push(with_items(&["a", "b"]));
    assert!(!Health::looks_scrambled(&small, set(&[]))); // fewer than 3
}

#[test]
fn settings_from_version_1_get_the_faster_defaults_unless_changed() {
    let old = Settings::migrate(Settings { version: 1, hover_delay_ms: 300, leave_delay_ms: 500, opacity: 55, ..Default::default() });
    assert_eq!(0, old.hover_delay_ms);
    assert_eq!(0, old.leave_delay_ms);
    assert_eq!(50, old.opacity);
    let mine = Settings::migrate(Settings { version: 1, hover_delay_ms: 700, opacity: 30, ..Default::default() });
    assert_eq!(700, mine.hover_delay_ms);
    assert_eq!(30, mine.opacity);
}

#[test]
fn colors_normalize() {
    let cases = [
        (Some("#1a2b3c"), "#1A2B3C"),
        (Some("1a2b3c"), "#1A2B3C"),
        (Some(""), ""),
        (None, ""),
        (Some("#12345"), ""),
        (Some("#GGGGGG"), ""),
    ];
    for (input, expected) in cases {
        assert_eq!(expected, Colors::normalize(input), "{input:?}");
    }
}

#[test]
fn colors_parse_and_pick_readable_text() {
    assert_eq!(Some((26, 43, 60)), Colors::parse(Some("#1A2B3C")));
    assert_eq!(None, Colors::parse(Some("nope")));
    assert!(Colors::is_light(236, 238, 242));
    assert!(!Colors::is_light(46, 54, 72));
    for p in Colors::PRESETS {
        assert_eq!(p.hex, Colors::normalize(Some(p.hex)));
    }
}

#[test]
fn shelf_colour_and_opacity_survive_clone() {
    let m = ShelfModel { tint: Some("#5E1F32".into()), opacity: Some(80), ..Default::default() }.clone();
    assert_eq!(Some("#5E1F32"), m.tint.as_deref());
    assert_eq!(Some(80), m.opacity);
}

#[test]
fn version_2_settings_roll_up_instantly_unless_the_delay_was_changed() {
    assert_eq!(0, Settings::migrate(Settings { version: 2, leave_delay_ms: 300, ..Default::default() }).leave_delay_ms);
    assert_eq!(800, Settings::migrate(Settings { version: 2, leave_delay_ms: 800, ..Default::default() }).leave_delay_ms);
    assert_eq!(0, Settings::default().leave_delay_ms);
}

#[test]
fn version_4_defaults_replace_untouched_values_only() {
    let d = Settings::default();
    assert_eq!((4, 50, 3, 0, 0), (d.corner_radius, d.opacity, d.label_lines, d.hover_delay_ms, d.leave_delay_ms));
    let old = Settings::migrate(Settings {
        version: 3,
        corner_radius: 8,
        opacity: 60,
        label_lines: 2,
        hover_delay_ms: 150,
        ..Default::default()
    });
    assert_eq!((4, 50, 3, 0), (old.corner_radius, old.opacity, old.label_lines, old.hover_delay_ms));
    let mine = Settings::migrate(Settings {
        version: 3,
        corner_radius: 12,
        opacity: 80,
        label_lines: 1,
        hover_delay_ms: 400,
        ..Default::default()
    });
    assert_eq!((12, 80, 1, 400), (mine.corner_radius, mine.opacity, mine.label_lines, mine.hover_delay_ms));
}

#[test]
fn old_layouts_become_a_first_tab() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    fs::write(
        &path,
        r#"{ "Version": 1, "Shelves": [ { "Title": "Games", "Items": ["a", "b"] }, { "Title": "Docs", "Portal": "C:\\Docs" } ] }"#,
    )
    .unwrap();
    let l = LayoutStore::load(&path);
    assert_eq!(1, l.shelves[0].tabs.len());
    assert_eq!(["a", "b"], l.shelves[0].tabs[0].items.as_slice());
    assert_eq!(Some(r"C:\Docs"), l.shelves[1].portal_ref());
    LayoutStore::save(&path, &l).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("\"Items\": null"));
    let back = LayoutStore::load(&path);
    assert_eq!(["a", "b"], back.shelves[0].items_ref());
}

#[test]
fn items_in_every_tab_are_shelved_and_found() {
    let mut l = Layout::new();
    let mut s = ShelfModel::default();
    s.tabs.push(ShelfTab { title: "Two".into(), items: vec!["x".into()], portal: None });
    s.tabs.push(ShelfTab { title: "Folder".into(), portal: Some(r"C:\Downloads".into()), items: vec!["ignored".into()] });
    l.shelves.push(s);
    l.shelve("a", 0, None, None); // the shown tab (the first)
    l.shelve("b", 0, None, Some(1));
    let s = &l.shelves[0];
    assert_eq!(["a"], s.tabs[0].items.as_slice());
    assert_eq!(["x", "b"], s.tabs[1].items.as_slice());
    assert_eq!(vec!["a", "x", "b"], l.all_shelved().collect::<Vec<_>>());
    assert_eq!(Some(0), l.shelf_of("x"));
    assert_eq!(None, l.shelf_of("ignored")); // portal tabs hold no desktop items
    l.shelve("x", 0, None, Some(0)); // between tabs
    assert_eq!(["a", "x"], l.shelves[0].tabs[0].items.as_slice());
    assert_eq!(["b"], l.shelves[0].tabs[1].items.as_slice());
    assert!(l.rename("b", "c"));
    assert_eq!(["c"], l.shelves[0].tabs[1].items.as_slice());
    let s = &mut l.shelves[0];
    s.active = 9;
    assert_eq!(Some(2), s.current_index()); // clamped
    let shown = s.current().clone();
    assert_eq!(s.tabs[2], shown);
    assert_eq!(2, s.active); // and repaired, as C#'s Current getter did
}

#[test]
fn empty_and_duplicate_shelf_ids_get_new_ones_on_load() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    fs::write(
        &path,
        r#"{ "Version": 1, "Shelves": [
            { "Id": "same", "Title": "A" }, { "Id": "same", "Title": "B" },
            { "Id": null, "Title": "C" }, { "Id": null, "Title": "D" }, { "Id": "", "Title": "E" } ] }"#,
    )
    .unwrap();
    let l = LayoutStore::load(&path);
    assert_eq!(5, l.shelves.len());
    assert_eq!("same", l.shelves[0].id); // the first keeps its id
    let ids: std::collections::HashSet<&str> = l.shelves.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(5, ids.len());
    assert!(l.shelves.iter().all(|s| !s.id.is_empty()));
    assert_eq!(Some(1), l.index_of_id(&l.shelves[1].id));

    // A layout whose ids are fine is left alone.
    let mut ok = l.clone();
    assert!(!ok.make_ids_unique());
    assert_eq!(l, ok);
}
