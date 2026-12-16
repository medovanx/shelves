//! Reading Fences backups (XML snapshots and .reg exports). The cases were checked against the C# version.

use shelves_core::compat::text::decode_text;
use shelves_core::model::{FencesBackup, FencesImport};

const SNAPSHOT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<SnapshotInfo xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <GUID>DailySnapshot3</GUID>
  <Groups>
    <ArrayOfString><string /><string>5</string></ArrayOfString>
    <ArrayOfString><string>0</string><string>6|2518|0|672|580|0|Games` |\\.\DISPLAY1` |1280|0|1920|1080|0|0|255|0|` |-1|1|1|1|0|{X} |0|0|0|</string></ArrayOfString>
  </Groups>
  <Icons>
    <ArrayOfString><string>C:\D\b.lnk</string><string>6|2635|2|117|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1</string></ArrayOfString>
    <ArrayOfString><string>C:\D\a.lnk</string><string>6|2539|2|21|2|0|1280|0|\\.\DISPLAY1|1|0|0||0|1|1</string></ArrayOfString>
  </Icons>
</SnapshotInfo>"#;

const REG: &str = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\Stardock\Fences\Groups]
@="5"
"0"="6|2518|0|672|580|0|Games` |\\\\.\\DISPLAY1` |1280|0|1920|1080|0|0|255|0|` |-1|1|1|1|0|{X} |0|0|0|"

[HKEY_CURRENT_USER\Software\Stardock\Fences\Icons]
"C:\\D\\b.lnk"="6|2635|2|117|2|0|1280|0|\\\\.\\DISPLAY1|1|0|0||0|1|1"
"C:\\D\\a.lnk"="6|2539|2|21|2|0|1280|0|\\\\.\\DISPLAY1|1|0|0||0|1|1"

[HKEY_CURRENT_USER\Software\Stardock\Fences\Other]
"x"="ignored""#;

#[test]
fn backups_give_the_same_fences() {
    for text in [SNAPSHOT, REG] {
        let data = FencesImport::read_backup(text).expect("a backup");
        let f = FencesImport::parse(&data.groups, data.icons.iter().map(|(k, v)| (k, v)));
        assert_eq!(1, f.len());
        let f = &f[0];
        assert_eq!("Games", f.title);
        assert_eq!(r"\\.\DISPLAY1", f.monitor);
        assert_eq!(vec![r"C:\D\a.lnk", r"C:\D\b.lnk"], f.items);
    }
}

#[test]
fn other_files_are_refused() {
    assert_eq!(None, FencesImport::read_backup("hello"));
    assert_eq!(None, FencesImport::read_backup("<SnapshotInfo><Groups/></SnapshotInfo>"));
    assert_eq!(None, FencesImport::read_backup("<SnapshotInfo><broken"));
}

// ---- Beyond the C# tests. ----

fn show(b: Option<FencesBackup>) -> String {
    match b {
        None => "NULL".into(),
        Some(d) => format!(
            "G=[{}] I=[{}]",
            d.groups.iter().map(|g| format!("<{g}>")).collect::<Vec<_>>().join("|"),
            d.icons.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("|")
        ),
    }
}

fn g(inner: &str) -> String {
    format!("<SnapshotInfo><Groups><ArrayOfString><string>0</string><string>{inner}</string></ArrayOfString></Groups></SnapshotInfo>")
}

#[test]
fn xml_reads_like_xdocument() {
    // Outputs of the C# FencesImport.ReadBackup on .NET 10.
    let one = "<SnapshotInfo><Groups><ArrayOfString><string>0</string><string>1</string></ArrayOfString></Groups></SnapshotInfo>";
    let cases: Vec<(String, &str)> = vec![
        (g("   "), "G=[<>] I=[]"),
        (g("<![CDATA[ a&b ]]>"), "G=[< a&b >] I=[]"),
        (g("x &amp; y &#65;"), "G=[<x & y A>] I=[]"),
        (g("a<b>inner</b>c"), "G=[<ainnerc>] I=[]"),
        (g("  pad  "), "G=[<  pad  >] I=[]"),
        (g("a\r\nb"), "G=[<a\nb>] I=[]"),
        (format!("<SnapshotInfo xmlns=\"urn:x\">{}", &one["<SnapshotInfo>".len()..]), "NULL"),
        (format!("  <?xml version=\"1.0\"?>{one}"), "NULL"),
        (format!("\u{FEFF}\u{FEFF}{one}"), "G=[<1>] I=[]"),
        (
            "<!DOCTYPE SnapshotInfo [<!ENTITY e \"ent\">]><SnapshotInfo><Groups><ArrayOfString><string>0</string><string>&e;</string></ArrayOfString></Groups></SnapshotInfo>".into(),
            "G=[<ent>] I=[]",
        ),
        (
            "<Root><SnapshotInfo/><Groups><ArrayOfString><string>a</string><string>b</string><string>c</string></ArrayOfString><ArrayOfString><string>only</string></ArrayOfString></Groups><Groups><ArrayOfString><string>a</string><string>second</string></ArrayOfString></Groups></Root>".into(),
            "G=[<b>] I=[]",
        ),
        (g("<x xml:space=\"preserve\">  </x>"), "G=[<  >] I=[]"),
        (
            "<SnapshotInfo><Groups><ArrayOfString><string>0</string><string>g</string></ArrayOfString></Groups><Icons><ArrayOfString><string>n</string><string>v</string><string>extra</string></ArrayOfString><ArrayOfString><string>short</string></ArrayOfString></Icons></SnapshotInfo>".into(),
            "G=[<g>] I=[n=v]",
        ),
    ];
    for (xml, expected) in cases {
        assert_eq!(expected, show(FencesImport::read_backup(&xml)), "{xml}");
    }
}

#[test]
fn reg_files_read_like_the_csharp_parser() {
    let reg = "REGEDIT4\n[HKEY_CURRENT_USER\\Software\\Stardock\\fences\\GROUPS]\r\r\n\"0\"=\"a\\\"b\\\\c\"\n\"1\"=dword:00000001\n\"2\" = \"sp\"\n\"3\"=\"unterminated\n\"4\"=\"trail\\\n[x\\Fences\\Icons]\n\"n\\\\a\"=\"v\"extra\n\"m\"\n";
    assert_eq!("G=[<a\"b\\c>|<unterminated>|<trail\\>] I=[n\\a=v]", show(FencesImport::read_backup(reg)));
    assert_eq!("NULL", show(FencesImport::read_backup("Windows Registry Editor Version 5.00\n[k\\Fences\\Icons]\n\"n\"=\"v\"")));
}

#[test]
fn regedit_utf16_exports_decode() {
    // regedit writes UTF-16 LE with a byte order mark.
    let mut bytes = vec![0xFF, 0xFE];
    for u in REG.replace('\n', "\r\n").encode_utf16() {
        bytes.extend(u.to_le_bytes());
    }
    let text = decode_text(&bytes);
    let data = FencesImport::read_backup(&text).expect("a backup");
    assert_eq!(1, data.groups.len());
    assert_eq!(2, data.icons.len());
}
