//! Turning Fences' saved groups and icons into shelves (the tests of the C# version, plus more).

use shelves_core::geometry::Box;
use shelves_core::model::{FencesImport, ImportedFence, Pt};

const GROUPS: [&str; 3] = [
    "6|2518|0|672|580|0|Games` |\\\\.\\DISPLAY1` |1280|0|1920|1080|0|0|255|0|` |-1|1|1|1|0|{CF5E5C43-F6DF-4FAD-8F3B-57AD26FC5959} |0|0|0|",
    "11|2902|483|288|290|0|Two`Words` |\\\\.\\DISPLAY1` |1280|0|1920|1080|0|0|255|0|` |-1|0|0|0|0|{9FD3D1B4-3B0A-466E-B3F4-0A522E8416AF} |0|0|0|",
    "broken",
];

const ICONS: [(&str, &str); 5] = [
    (r"C:\D\b.lnk", r"6|2635|2|117|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1"),
    (r"C:\D\a.lnk", r"6|2539|2|21|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1"),
    (r"C:\D\c.lnk", r"6|2539|98|21|98|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1"),
    (r"C:\D\loose.lnk", r"-1|1291|2|1291|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1"),
    (r"C:\D\x.lnk", r"11|2923|485|21|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1"),
];

fn parse() -> Vec<ImportedFence> {
    FencesImport::parse(GROUPS, ICONS)
}

#[test]
fn reads_fences_with_titles_monitors_and_bounds() {
    let f = parse();
    assert_eq!(2, f.len());
    assert_eq!("Games", f[0].title);
    assert_eq!(r"\\.\DISPLAY1", f[0].monitor);
    assert_eq!(Box::new(2518, 0, 672, 580), f[0].bounds);
    assert_eq!(Pt::new(1280, 0), f[0].monitor_origin);
    assert_eq!("Two Words", f[1].title);
}

#[test]
fn icons_come_in_reading_order_and_loose_ones_are_left_out() {
    let f = parse();
    assert_eq!(vec![r"C:\D\a.lnk", r"C:\D\b.lnk", r"C:\D\c.lnk"], f[0].items);
    assert_eq!(vec![r"C:\D\x.lnk"], f[1].items);
    assert!(!f.iter().flat_map(|x| &x.items).any(|n| n.contains("loose")));
}

// ---- Beyond the C# tests: the number rules, checked against the C# version on .NET 10. ----

#[test]
fn numbers_parse_like_int_try_parse() {
    let groups = [
        "1| 10 |+20|-0| 40\t|0|A`B` |M|1|2|3|4",
        "2|1|1|0|5|0|zero|M|0|0|0|0",
        "x|1|1|1|1|0|bad|M|0|0|0|0",
        " 3 |1|1|1|1|0|ws id|M|9999999999|0|0|0",
        "4|1|1|1|1|0|short",
        "5|1|1|1|1|0|nul|M|1\0|2|3|4",
        "1|5|5|5|5|0|dup|M|0|0|0|0",
    ];
    let icons = [
        ("i1", "1|0|0|5|2"),
        ("i2", "1|0|0|3|2"),
        ("i3", "1|0|0|1|1"),
        ("i4", " 1 |0|0|1|x"),
        ("i5", "+3|0|0|0|0"),
        ("i6", "-0|0|0|0|0"),
        ("i7", "1|0|0|0"),
        ("i8", "1|0|0|2|1"),
    ];
    let f = FencesImport::parse(groups, icons);
    let text: Vec<String> = f
        .iter()
        .map(|f| {
            let b = f.bounds;
            format!(
                "{};{};{};{},{},{},{};{},{};{}",
                f.id,
                f.title,
                f.monitor,
                b.x,
                b.y,
                b.w,
                b.h,
                f.monitor_origin.x,
                f.monitor_origin.y,
                f.items.join(",")
            )
        })
        .collect();
    assert_eq!(vec!["3;ws id;M;1,1,1,1;0,0;i5", "5;nul;M;1,1,1,1;1,2;", "1;dup;M;5,5,5,5;0,0;i4,i3,i8,i2,i1"], text);
}
