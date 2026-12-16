use std::collections::HashMap;

use super::layout::Pt;
use crate::compat::text::{ends_with_ignore_case, try_parse_int};
use crate::geometry::Box;

/// One fence read from Stardock Fences' settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedFence {
    /// The fence's id.
    pub id: i32,
    /// Its title.
    pub title: String,
    /// Its monitor's device name, such as `\\.\DISPLAY1`.
    pub monitor: String,
    /// Its bounds in the desktop list view's coordinates (C#'s `Box` property; `box` is a Rust keyword).
    pub bounds: Box,
    /// The origin of its monitor in the same coordinates.
    pub monitor_origin: Pt,
    /// The parsing names of its icons, in reading order (row by row, left to right).
    pub items: Vec<String>,
}

/// The Groups and Icons values from one of Fences' backups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FencesBackup {
    /// The Groups values.
    pub groups: Vec<String>,
    /// The Icons values: (parsing name, value).
    pub icons: Vec<(String, String)>,
}

/// Reads Stardock Fences' layout (its registry values under `HKCU\Software\Stardock\Fences`, or the same values in
/// its snapshot XML). Positions there are in the desktop list view's coordinates, like Explorer's own icon
/// positions. (A C# static class.)
pub struct FencesImport;

/// `int.TryParse(s.Trim(), out v) ? v : 0`.
fn num(s: &str) -> i32 {
    try_parse_int(s.trim()).unwrap_or(0)
}

/// Fences writes a space as a backquote and pads fields with one.
fn unescape(s: &str) -> String {
    s.replace('`', " ").trim().to_owned()
}

impl FencesImport {
    /// `groups`: the Groups values (``"id|x|y|w|h|?|title` |monitor` |monX|monY|monW|monH|..."``).
    /// `icons`: the Icons values, keyed by parsing name (`"fenceId|x|y|xInFence|yInFence|..."`).
    ///
    /// Groups with fewer than 12 fields, a bad id or an empty box are skipped; icons with fewer than 5
    /// fields or a negative id (loose icons) belong to no fence.
    pub fn parse<G, K, V>(groups: impl IntoIterator<Item = G>, icons: impl IntoIterator<Item = (K, V)>) -> Vec<ImportedFence>
    where
        G: AsRef<str>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        // Icons by fence id, in reading order inside the fence (row by row, left to right).
        let mut by_fence: HashMap<i32, Vec<(i32, i32, String)>> = HashMap::new();
        for (name, value) in icons {
            let f: Vec<&str> = value.as_ref().split('|').collect();
            if f.len() <= 4 {
                continue;
            }
            match try_parse_int(f[0]) {
                Some(id) if id >= 0 => by_fence.entry(id).or_default().push((num(f[4]), num(f[3]), name.as_ref().to_owned())),
                _ => {}
            }
        }
        let by_fence: HashMap<i32, Vec<String>> = by_fence
            .into_iter()
            .map(|(id, mut v)| {
                v.sort_by_key(|x| (x.0, x.1)); // stable, like LINQ's OrderBy().ThenBy()
                (id, v.into_iter().map(|x| x.2).collect())
            })
            .collect();

        let mut res = Vec::new();
        for raw in groups {
            let f: Vec<&str> = raw.as_ref().split('|').collect();
            if f.len() < 12 {
                continue;
            }
            let Some(id) = try_parse_int(f[0]) else { continue };
            let bounds = Box::new(num(f[1]), num(f[2]), num(f[3]), num(f[4]));
            if bounds.w <= 0 || bounds.h <= 0 {
                continue;
            }
            res.push(ImportedFence {
                id,
                title: unescape(f[6]),
                monitor: unescape(f[7]),
                bounds,
                monitor_origin: Pt::new(num(f[8]), num(f[9])),
                items: by_fence.get(&id).cloned().unwrap_or_default(),
            });
        }
        res
    }

    /// The Groups and Icons values from one of Fences' own backups: a snapshot XML (Fences' daily backups and
    /// saved snapshots), or a .reg export of `HKCU\Software\Stardock\Fences`. Returns `None` for anything else.
    /// (The app reads the file with [`crate::compat::read_all_text`], which decodes regedit's UTF-16.)
    pub fn read_backup(text: &str) -> Option<FencesBackup> {
        let text = text.trim_start_matches('\u{FEFF}');
        if text.contains("<SnapshotInfo") {
            return Self::from_snapshot(text);
        }
        if text.contains("Windows Registry Editor") || text.contains("REGEDIT4") {
            return Self::from_reg(text);
        }
        None
    }

    fn from_snapshot(xml: &str) -> Option<FencesBackup> {
        // .NET refuses an XML declaration after white space.
        let lead = xml.len() - xml.trim_start_matches([' ', '\t', '\r', '\n']).len();
        if lead > 0 && xml[lead..].starts_with("<?xml") && xml[lead + 5..].starts_with([' ', '\t', '\r', '\n', '?']) {
            return None;
        }
        let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
        let doc = roxmltree::Document::parse_with_options(xml, opts).ok()?;
        let named = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().is_none();
        let pairs = |section: &str| -> Vec<Vec<String>> {
            let root = doc.root_element();
            let Some(sec) = root.children().find(|n| named(n, section)) else { return Vec::new() };
            sec.children()
                .filter(|n| named(n, "ArrayOfString"))
                .map(|a| a.children().filter(|n| named(n, "string")).map(|e| element_value(&e)).collect::<Vec<_>>())
                .filter(|a| a.len() >= 2)
                .collect()
        };
        let groups: Vec<String> = pairs("Groups").into_iter().map(|mut a| a.swap_remove(1)).collect();
        let icons: Vec<(String, String)> = pairs("Icons")
            .into_iter()
            .map(|a| {
                let mut it = a.into_iter();
                let k = it.next().unwrap_or_default();
                (k, it.next().unwrap_or_default())
            })
            .collect();
        if groups.is_empty() { None } else { Some(FencesBackup { groups, icons }) }
    }

    /// A regedit export: string values under the `Fences\Groups` and `Fences\Icons` keys.
    fn from_reg(reg: &str) -> Option<FencesBackup> {
        let mut groups = Vec::new();
        let mut icons = Vec::new();
        let mut section: Option<bool> = None; // Some(true): groups, Some(false): icons
        for raw in reg.split('\n') {
            let line: Vec<char> = raw.trim_end_matches('\r').chars().collect();
            if line.first() == Some(&'[') {
                let s: String = line.iter().collect();
                section = if ends_with_ignore_case(&s, "\\Fences\\Groups]") {
                    Some(true)
                } else if ends_with_ignore_case(&s, "\\Fences\\Icons]") {
                    Some(false)
                } else {
                    None
                };
                continue;
            }
            let Some(is_groups) = section else { continue };
            if line.first() != Some(&'"') {
                continue;
            }
            // "name"="value", with \\ and \" escaped in both.
            let mut i = 1;
            let name = read_quoted(&line, &mut i);
            if i >= line.len() || line[i] != '=' || i + 1 >= line.len() || line[i + 1] != '"' {
                continue;
            }
            i += 2;
            let value = read_quoted(&line, &mut i);
            if is_groups {
                groups.push(value);
            } else {
                icons.push((name, value));
            }
        }
        if groups.is_empty() { None } else { Some(FencesBackup { groups, icons }) }
    }
}

fn read_quoted(s: &[char], i: &mut usize) -> String {
    let mut sb = String::new();
    while *i < s.len() {
        let c = s[*i];
        *i += 1;
        if c == '\\' && *i < s.len() {
            sb.push(s[*i]);
            *i += 1;
            continue;
        }
        if c == '"' {
            break;
        }
        sb.push(c);
    }
    sb
}

/// `XElement.Value` as `XDocument.Parse` builds it: the text of every descendant, where text that is only XML
/// white space is dropped (insignificant white space) unless inside `xml:space="preserve"`.
fn element_value(e: &roxmltree::Node) -> String {
    let mut s = String::new();
    for n in e.descendants().filter(|n| n.is_text()) {
        let t = n.text().unwrap_or_default();
        if t.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')) && !preserves_space(&n) {
            continue;
        }
        s.push_str(t);
    }
    s
}

fn preserves_space(n: &roxmltree::Node) -> bool {
    n.ancestors().filter(|a| a.is_element()).find_map(|a| a.attribute((roxmltree::NS_XML_URI, "space"))).is_some_and(|v| v == "preserve")
}
