//! JSON compatibility with the C# version: the fixtures were written by the C# `Shelves.Core` itself
//! (System.Text.Json, .NET 10, Windows), and the expected outputs of the read tables are what the C#
//! version produced for the same inputs.

mod common;

use std::fs;

use common::{TempDir, fixture, nl};
use shelves_core::compat::{CiMap, DateTime, DateTimeKind};
use shelves_core::geometry::{Edge, RelBox};
use shelves_core::model::{
    Colors, IconSize, Json, Layout, LayoutStore, NEW_LINE, Pt, Settings, ShelfModel, ShelfTab, Snapshot, SnapshotStore, SortBy, TitleAlign,
};

/// The layout the C# reference program built for layout-rich.json.
fn rich_layout() -> Layout {
    let mut l = Layout::new();
    let mut a = ShelfModel {
        id: "0123456789abcdef0123456789abcdef".into(),
        title: "Games \"quoted\" <b>&'+` \\ tab\t nl\n cr\r ctl\u{1} del\u{7f}".into(),
        monitor: r"\\.\DISPLAY1".into(),
        rel: RelBox::new(0.1, 1.0 / 3.0, 1e-7, 1.0),
        edge: Edge::Right,
        rolled: true,
        pinned: true,
        icon_size: IconSize::Large,
        sort: SortBy::Date,
        tint: Some("#5E1F32".into()),
        opacity: Some(80),
        ..Default::default()
    };
    a.set_items(vec![r"C:\Users\x\Desktop\a.lnk".into(), "ألعاب".into(), "emoji 😀 é ß".into()]);
    a.tabs.push(ShelfTab { title: "Folder".into(), portal: Some(r"C:\Downloads".into()), items: vec![] });
    a.active = 1;
    let b = ShelfModel {
        id: "ffffffffffffffffffffffffffffffff".into(),
        rel: RelBox::new(0.0, 0.5, 2.5e15, 0.30000000000000004),
        ..Default::default()
    };
    l.shelves.extend([a, b]);
    l.home.insert("one", Pt::new(1, 2));
    l.home.insert("two", Pt::new(-3, 4));
    l.home.insert("three", Pt::new(5, 6));
    l.home.remove("one");
    l.home.insert("Four", Pt::new(7, 8)); // reuses one's slot
    l.rename("two", "TWO"); // remove + add: reuses the slot
    l.desk.insert("d", Pt::new(i32::MAX, i32::MIN));
    l
}

#[test]
fn layout_is_written_byte_for_byte_like_csharp() {
    let expected = fixture("layout-rich.json");
    assert_eq!(expected, Json::serialize(&rich_layout()).unwrap());
    assert_eq!(expected, Json::serialize(&rich_layout().clone()).unwrap());
    let empty = Layout { shelves: vec![ShelfModel { id: "x".into(), ..Default::default() }], ..Default::default() };
    assert_eq!(fixture("layout-empty.json"), Json::serialize(&empty).unwrap());
}

#[test]
fn snapshots_from_before_desk_read() {
    // A snapshot written by 1.2.2 (no Desk), with a local time.
    let text = nl(
        "{\n  \"Name\": \"Automatic\",\n  \"Time\": \"2026-11-22T00:00:45.1856608+02:00\",\n  \"Auto\": true,\n  \"Layout\": {\n    \"Version\": 1,\n    \"Shelves\": [],\n    \"Home\": {\n      \"C:\\\\D\\\\a.lnk\": {\n        \"X\": 1,\n        \"Y\": 2\n      }\n    }\n  }\n}",
    );
    let snap: Snapshot = Json::deserialize(&text).unwrap().unwrap();
    assert_eq!(Some(&Pt::new(1, 2)), snap.layout.home.get(r"c:\d\A.LNK"));
    assert!(snap.layout.desk.is_empty());
    let utc = DateTime::new(2026, 11, 21, 22, 0, 45).unwrap().add_ticks(1856608);
    assert_eq!(utc, snap.time.to_universal_time());
}

#[test]
fn csharp_layout_files_read_and_write_back_unchanged() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    let text = fixture("layout-rich.json");
    fs::write(&path, &text).unwrap();
    let l = LayoutStore::load(&path);
    assert_eq!(rich_layout(), l);
    assert_eq!(vec!["Four", "TWO", "three"], l.home.keys().collect::<Vec<_>>());
    let a = &l.shelves[0];
    assert_eq!(1, a.active);
    assert_eq!(Some(r"C:\Downloads"), a.portal_ref());
    assert_eq!("emoji 😀 é ß", a.tabs[0].items[2]);
    LayoutStore::save(&path, &l).unwrap();
    assert_eq!(text.as_bytes(), fs::read(&path).unwrap().as_slice()); // no byte order mark, same bytes
    assert!(!dir.path().join("layout.json.tmp").exists());
}

#[test]
fn settings_are_written_byte_for_byte_like_csharp() {
    assert_eq!(fixture("settings-default.json"), Json::serialize(&Settings::default()).unwrap());
    let s = Settings {
        language: "ar".into(),
        start_with_windows: false,
        desktop_menu: true,
        opacity: 73,
        tint: "#ABCDEF".into(),
        title_align: TitleAlign::Right,
        default_icon_size: IconSize::Small,
        last_update_check: DateTime::new(2026, 12, 16, 10, 20, 30).unwrap().with_kind(DateTimeKind::Utc).add_ticks(1234567),
        ..Default::default()
    };
    let expected = fixture("settings-utc.json");
    assert_eq!(expected, Json::serialize(&s).unwrap());
    let back: Settings = Json::deserialize(&expected).unwrap().unwrap();
    assert_eq!(s, back);
    assert_eq!(DateTimeKind::Utc, back.last_update_check.kind());
}

#[test]
fn snapshots_from_csharp_read_with_their_local_time() {
    let snap: Snapshot = Json::deserialize(&fixture("snapshot-local.json")).unwrap().unwrap();
    // Written as 2026-11-01T09:00:00.123+02:00: the same instant in this machine's zone.
    assert_eq!(DateTimeKind::Local, snap.time.kind());
    let utc = DateTime::new(2026, 11, 1, 7, 0, 0).unwrap().with_kind(DateTimeKind::Utc).add_milliseconds(123.0);
    assert_eq!(utc, snap.time.to_universal_time());
    assert_eq!("Daily", snap.name);
    assert!(snap.auto);
    assert_eq!(Layout::new(), snap.layout);
    // And back: a local time is written with the local offset and reads as the same local time.
    let json = Json::serialize(&snap).unwrap();
    assert!(!json.contains("\\u002B")); // dates are written unescaped, unlike other strings
    let back: Snapshot = Json::deserialize(&json).unwrap().unwrap();
    assert_eq!(snap, back);
    assert_eq!(DateTimeKind::Local, back.time.kind());
}

#[test]
fn snapshot_files_are_named_and_written_like_csharp() {
    let dir = TempDir::new();
    let store = SnapshotStore::new(dir.path().join("snapshots"));
    let t = DateTime::new(2026, 11, 1, 9, 5, 7).unwrap().add_ticks(1_239_999);
    let p = store.save(&rich_layout(), "Mine", false, t).unwrap();
    assert_eq!("20261101-090507-123.json", p.file_name().unwrap().to_str().unwrap());
    let p2 = store.save(&Layout::new(), "Auto", true, t.add_days(1.0)).unwrap();
    assert_eq!("20261102-090507-123-auto.json", p2.file_name().unwrap().to_str().unwrap());
    let text = fs::read_to_string(&p).unwrap();
    assert!(text.starts_with(&nl(
        "{\n  \"Name\": \"Mine\",\n  \"Time\": \"2026-11-01T09:05:07.1239999\",\n  \"Auto\": false,\n  \"Layout\": {\n    \"Version\": 1,"
    )));
    // Upper-case extensions count, other files and folders do not.
    fs::copy(&p, dir.path().join("snapshots").join("COPY.JSON")).unwrap();
    fs::write(dir.path().join("snapshots").join("broken.json"), "{").unwrap();
    fs::write(dir.path().join("snapshots").join("null.json"), "null").unwrap();
    fs::write(dir.path().join("snapshots").join("x.json.tmp"), "{}").unwrap();
    fs::create_dir(dir.path().join("snapshots").join("dir.json")).unwrap();
    let all = store.list();
    assert_eq!(3, all.len());
    assert_eq!("Auto", all[0].1.name);
    store.delete(&p2);
    store.delete(&p2); // already gone: ignored
    assert_eq!(2, store.list().len());
}

/// Runs an input through what the C# app did on load (Read, then Migrate, then Serialize).
fn load_layout_text(input: &str) -> String {
    match Json::deserialize::<Layout>(input) {
        Err(_) => "FAIL".into(),
        Ok(None) => "NULL".into(),
        Ok(Some(l)) => Json::serialize(&LayoutStore::migrate(l)).unwrap(),
    }
}

#[test]
fn layouts_read_like_csharp() {
    let inputs: Vec<String> = Json::deserialize(&fixture("layout-inputs.json")).unwrap().unwrap();
    let outputs: Vec<String> = Json::deserialize(&fixture("layout-outputs.json")).unwrap().unwrap();
    assert_eq!(inputs.len(), outputs.len());
    for (i, (input, csharp)) in inputs.iter().zip(&outputs).enumerate() {
        let mut expected = nl(csharp);
        // The known differences, all for hand-edited files:
        if csharp.starts_with("THROW") {
            expected = "FAIL".into(); // a number too large for a double crashed the C# app; here the file is broken
        }
        expected = expected.replace("\"Id\": null", "\"Id\": \"\""); // a null id reads as ""
        expected = expected.replace("\"Edge\": 9", "\"Edge\": \"None\"").replace("\"Edge\": -1", "\"Edge\": \"None\""); // no such variant
        assert_eq!(expected, load_layout_text(input), "input {i}: {input}");
    }
}

#[test]
fn settings_read_like_csharp() {
    let inputs: Vec<String> = Json::deserialize(&fixture("settings-inputs.json")).unwrap().unwrap();
    let outputs: Vec<String> = Json::deserialize(&fixture("settings-outputs.json")).unwrap().unwrap();
    assert_eq!(inputs.len(), outputs.len());
    for (input, csharp) in inputs.iter().zip(&outputs) {
        let got = match Json::deserialize::<Settings>(input) {
            Err(_) => None,
            Ok(None) => unreachable!(),
            Ok(Some(s)) => Some(Settings::migrate(s)),
        };
        if csharp == "FAIL" {
            assert!(got.is_none(), "{input}");
            continue;
        }
        let s = got.unwrap_or_else(|| panic!("{input}"));
        let (json, rest) = csharp.split_once(" KIND=").unwrap();
        let (kind, ticks) = rest.split_once(" TICKS=").unwrap();
        let ticks: i64 = ticks.parse().unwrap();
        assert_eq!(kind, format!("{:?}", s.last_update_check.kind()), "{input}");
        if s.last_update_check.kind() == DateTimeKind::Local {
            // Local times depend on the machine's zone: compare the instant, and the rest of the file.
            let expected: Settings = Json::deserialize(json).unwrap().unwrap();
            assert_eq!(expected.last_update_check.to_universal_time(), s.last_update_check.to_universal_time(), "{input}");
            let mut s2 = s.clone();
            s2.last_update_check = DateTime::MIN_VALUE;
            let mut e2 = expected;
            e2.last_update_check = DateTime::MIN_VALUE;
            assert_eq!(Json::serialize(&e2).unwrap(), Json::serialize(&s2).unwrap(), "{input}");
        } else {
            assert_eq!(ticks, s.last_update_check.ticks(), "{input}");
            assert_eq!(nl(json), Json::serialize(&s).unwrap(), "{input}");
        }
    }
}

#[test]
fn dates_parse_like_system_text_json() {
    // (text, kind, ticks: UTC ticks for local results) from the C# reference run.
    let cases: [(&str, Option<(DateTimeKind, i64)>); 27] = [
        ("2026-12-16T10:20Z", Some((DateTimeKind::Utc, 639330132000000000))),
        ("2026-12-16T10:20+01:00", Some((DateTimeKind::Local, 639330096000000000))),
        ("2026-12-16T10:20:30.1234567890123456", Some((DateTimeKind::Unspecified, 639330132301234567))),
        ("2026-12-16T10:20:30.12345678901234567", None),
        ("2026-12-16T10:20:30+14:00", Some((DateTimeKind::Local, 639329628300000000))),
        ("2026-12-16T10:20:30+15:00", None),
        ("2026-12-16T10:20:30+05:60", None),
        ("2026-12-16T10:20:30-00:00", Some((DateTimeKind::Local, 639330132300000000))),
        ("0000-01-01", None),
        ("9999-12-31T23:59:59.9999999", Some((DateTimeKind::Unspecified, 3155378975999999999))),
        ("9999-12-31T23:59:59.9999999Z", Some((DateTimeKind::Utc, 3155378975999999999))),
        ("0001-01-01T00:00:00+01:00", None),
        ("2026-12-16T10:20:30.5+02", Some((DateTimeKind::Local, 639330060305000000))),
        ("2026-12-16T1:20:30", None),
        ("2026-1-16", None),
        ("+2026-12-16", None),
        ("2026-12-16T10:20:30 ", None),
        (" 2026-12-16", None),
        ("2026-12-16T10:20:30.", None),
        ("2026-12-16T10", None),
        ("2026-12-16T", None),
        ("2024-02-29", Some((DateTimeKind::Unspecified, 638447616000000000))),
        ("2023-02-29", None),
        ("2026-12-16T10:20:30+1", None),
        ("2026-12-16T10:20:30+01:", None),
        ("2026-12-16T10:20:30Z+01", None),
        ("2026-12-16T23:59:59.99999995", Some((DateTimeKind::Unspecified, 639330623999999999))),
    ];
    for (text, expected) in cases {
        let got = DateTime::parse_iso(text).map(|d| {
            let ticks = if d.kind() == DateTimeKind::Local { d.to_universal_time().ticks() } else { d.ticks() };
            (d.kind(), ticks)
        });
        assert_eq!(expected, got, "{text}");
    }
    for text in [
        "2026-12-16 10:20:30",
        "2026-12-16t10:20:30",
        "2026-12-16T24:00:00",
        "2026-12-16T10:20:30z",
        "2026-12-16T10:20:30+0530",
        "2026-12-16T10:20:60",
    ] {
        assert_eq!(None, DateTime::parse_iso(text), "{text}");
    }
    let t = DateTime::new(2026, 11, 1, 9, 0, 0).unwrap();
    assert_eq!(639292499999913600, t.add_days(1.5).add_days(-0.0000001).ticks());
    assert_eq!("9999-12-31T23:59:59.9999999", DateTime::MAX_VALUE.to_iso_string());
    assert_eq!("0001-01-01T00:00:00", DateTime::MIN_VALUE.to_iso_string());
}

#[test]
fn strings_are_escaped_like_system_text_json() {
    let strs =
        ["plain", "\"", "\\", "/", "<>&'+`", "\u{8}\u{c}\n\r\t\0\u{1f}\u{7f}", "é", "ß", "😀", "\u{2028}", "~ !#$%()*,-.:;=?@[]^_{|}"];
    assert_eq!(fixture("strings.json"), Json::serialize(&strs).unwrap());
    let back: Vec<String> = Json::deserialize(&fixture("strings.json")).unwrap().unwrap();
    assert_eq!(strs.to_vec(), back);
    let mut m = CiMap::new();
    m.insert("k\"<é", 1);
    assert_eq!(fixture("strings-dict.json"), Json::serialize(&m).unwrap());
}

#[test]
fn colors_normalize_like_csharp() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        #[serde(rename = "In")]
        input: Option<String>,
        norm: String,
        parse: String,
    }
    let rows: Vec<Row> = serde_json::from_str(&fixture("colors.json")).unwrap();
    assert_eq!(19, rows.len());
    for r in rows {
        assert_eq!(r.norm, Colors::normalize(r.input.as_deref()), "{:?}", r.input);
        let p = Colors::parse(r.input.as_deref()).map_or("null".into(), |(a, b, c)| format!("{a},{b},{c}"));
        assert_eq!(r.parse, p, "{:?}", r.input);
    }
    assert_eq!("#000FFF", Colors::to_hex(0, 15, 255));
    assert_eq!("#100FFFFFFFF1000", Colors::to_hex(256, -1, 4096));
}

#[test]
fn files_with_a_byte_order_mark_or_in_utf16_read() {
    let dir = TempDir::new();
    let path = dir.path().join("settings.json");
    let text = r#"{ "Opacity": 70, "Tint": "abcdef" }"#;
    fs::write(&path, [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat()).unwrap();
    let s = Settings::load(&path);
    assert_eq!((70, "#ABCDEF"), (s.opacity, s.tint.as_str()));
    let mut utf16 = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        utf16.extend(u.to_le_bytes());
    }
    fs::write(&path, utf16).unwrap();
    assert_eq!(70, Settings::load(&path).opacity);
    fs::write(&path, "null").unwrap();
    assert_eq!(Settings::default(), Settings::load(&path));
    s.save(&path).unwrap();
    let written = fs::read(&path).unwrap();
    assert_eq!(b'{', written[0]);
    assert!(String::from_utf8(written).unwrap().contains(&format!(",{NEW_LINE}  \"Tint\": \"#ABCDEF\",{NEW_LINE}")));
}

#[test]
fn non_finite_numbers_are_not_written() {
    let dir = TempDir::new();
    let path = dir.path().join("layout.json");
    LayoutStore::save(&path, &Layout::new()).unwrap();
    let before = fs::read(&path).unwrap();
    let mut l = Layout::new();
    l.shelves.push(ShelfModel { rel: RelBox::new(f64::NAN, 0.0, 0.0, 0.0), ..Default::default() });
    assert!(LayoutStore::save(&path, &l).is_err());
    assert_eq!(before, fs::read(&path).unwrap()); // left as it was
}

#[test]
fn missing_ids_get_a_new_guid() {
    let l: Layout = Json::deserialize(r#"{"Shelves":[{},{}]}"#).unwrap().unwrap();
    let (a, b) = (&l.shelves[0].id, &l.shelves[1].id);
    assert_eq!(32, a.len());
    assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_ne!(a, b);
}

/// Checks real files written by the C# app (read only): set SHELVES_JSON_CHECK to a `;`-separated list of
/// layout.json, settings.json or snapshot paths. Each must read, and write back to the same bytes.
#[test]
#[ignore = "needs SHELVES_JSON_CHECK"]
fn real_csharp_files_round_trip() {
    let list = std::env::var("SHELVES_JSON_CHECK").expect("SHELVES_JSON_CHECK");
    for p in list.split(';').filter(|p| !p.is_empty()) {
        let text = shelves_core::compat::read_all_text(std::path::Path::new(p)).unwrap();
        let name = std::path::Path::new(p).file_name().unwrap().to_string_lossy().to_lowercase();
        let again = if name == "settings.json" {
            Json::serialize(&Json::deserialize::<Settings>(&text).unwrap().unwrap()).unwrap()
        } else if name == "layout.json" {
            Json::serialize(&Json::deserialize::<Layout>(&text).unwrap().unwrap()).unwrap()
        } else {
            Json::serialize(&Json::deserialize::<Snapshot>(&text).unwrap().unwrap()).unwrap()
        };
        let mut again = again;
        if !text.contains("\"Desk\"") {
            // Written before Desk existed: the C# version added the same empty map when it saved.
            for indent in ["  ", "    "] {
                again = again.replace(&format!(",{NEW_LINE}{indent}\"Desk\": {{}}"), "");
            }
        }
        let at = text.bytes().zip(again.bytes()).position(|(a, b)| a != b);
        assert!(at.is_none() && text.len() == again.len(), "{p}: differs at byte {at:?} (lengths {} and {})", text.len(), again.len());
    }
}
