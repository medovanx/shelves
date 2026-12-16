//! `L`: English and Arabic UI text.

use shelves_core::compat::DateTime;
use std::cell::Cell;
use std::fmt::Display;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// English and Arabic UI text.
pub struct L;

thread_local! {
    static AR: Cell<bool> = const { Cell::new(false) };
}

/// Key, English, Arabic (C# `L.D`, same order).
static D: &[(&str, &str, &str)] = &[
    ("AppName", "Shelves", "الرفوف"),
    ("NewShelf", "New shelf", "رف جديد"),
    ("CreateShelfHere", "Create shelf here", "إنشاء رف هنا"),
    ("Cancel", "Cancel", "إلغاء"),
    ("DropMove", "Move to {0}", "نقل إلى {0}"),
    ("DropCopy", "Copy to {0}", "نسخ إلى {0}"),
    ("DropLink", "Create link in {0}", "إنشاء ارتباط في {0}"),
    ("DropOpen", "Open with {0}", "فتح باستخدام {0}"),
    ("Save", "Save", "حفظ"),
    ("DefaultTitle", "Shelf", "رف"),
    ("DefaultPortalTitle", "{0}", "{0}"),
    ("Rename", "Rename", "إعادة تسمية"),
    ("NewTab", "New tab", "تبويب جديد"),
    ("TabN", "Tab {0}", "تبويب {0}"),
    ("RenameTab", "Rename tab", "إعادة تسمية التبويب"),
    ("DeleteTab", "Delete tab", "حذف التبويب"),
    ("MoveTabLeft", "Move left", "نقل لليسار"),
    ("MoveTabRight", "Move right", "نقل لليمين"),
    (
        "DeleteTabAsk",
        "Delete the tab \"{0}\"? Its icons go back to the desktop. No files are deleted.",
        "حذف التبويب \"{0}\"؟ ستعود أيقوناته إلى سطح المكتب، ولن يُحذف أي ملف.",
    ),
    ("RollUp", "Roll up", "طي"),
    ("PinOpen", "Pin open", "تثبيت مفتوحًا"),
    ("Unroll", "Open", "فتح"),
    ("Dock", "Dock", "تثبيت على الحافة"),
    ("DockLeft", "Left edge", "الحافة اليسرى"),
    ("DockRight", "Right edge", "الحافة اليمنى"),
    ("DockTop", "Top edge", "الحافة العليا"),
    ("DockBottom", "Bottom edge", "الحافة السفلى"),
    ("Undock", "Undock", "إلغاء التثبيت"),
    ("Sort", "Sort by", "الترتيب حسب"),
    ("SortNone", "My order", "ترتيبي"),
    ("SortName", "Name", "الاسم"),
    ("SortType", "Type", "النوع"),
    ("SortDate", "Date modified", "تاريخ التعديل"),
    ("IconSize", "Icon size", "حجم الأيقونات"),
    ("SizeSmall", "Small", "صغير"),
    ("SizeMedium", "Medium", "متوسط"),
    ("SizeLarge", "Large", "كبير"),
    ("MakePortal", "Show a folder…", "عرض مجلد…"),
    ("StopPortal", "Stop showing the folder", "إيقاف عرض المجلد"),
    ("OpenFolder", "Open in Explorer", "فتح في المستكشف"),
    ("DeleteShelf", "Delete shelf", "حذف الرف"),
    (
        "DeleteShelfAsk",
        "Delete the shelf \"{0}\"? Its icons go back to the desktop. No files are deleted.",
        "حذف الرف \"{0}\"؟ ستعود أيقوناته إلى سطح المكتب، ولن يُحذف أي ملف.",
    ),
    ("Empty", "Drag icons here", "اسحب الأيقونات إلى هنا"),
    ("EmptyPortal", "This folder is empty", "هذا المجلد فارغ"),
    ("PortalMissing", "Folder not found", "المجلد غير موجود"),
    ("HideAll", "Hide desktop", "إخفاء سطح المكتب"),
    ("ShowAll", "Show desktop", "إظهار سطح المكتب"),
    ("Snapshots", "Snapshots", "اللقطات"),
    ("SaveSnapshot", "Save snapshot", "حفظ لقطة"),
    ("SnapshotName", "Snapshot {0}", "لقطة {0}"),
    ("AutoSnapshot", "Automatic", "تلقائية"),
    ("NoSnapshots", "No snapshots yet", "لا توجد لقطات بعد"),
    (
        "RestoreSnapshotAsk",
        "Restore the layout from \"{0}\"? Your current shelves are replaced.",
        "استعادة الترتيب من \"{0}\"؟ ستُستبدل الرفوف الحالية.",
    ),
    ("ImportFences", "Import from Fences", "استيراد من Fences"),
    ("ImportFencesFile", "Import from a Fences backup…", "استيراد من نسخة احتياطية لـ Fences…"),
    ("FencesBackupFilter", "Fences backups", "نسخ Fences الاحتياطية"),
    (
        "NotFencesBackup",
        "That file is not a Fences backup. Pick one of Fences' daily snapshots (an .xml file in its Backups folder) or a .reg export of its settings.",
        "هذا الملف ليس نسخة احتياطية لـ Fences. اختر إحدى لقطاته اليومية (ملف ‎.xml في مجلد Backups) أو ملف ‎.reg لإعداداته.",
    ),
    ("ImportedFences", "Added {0} shelves from Fences.", "أُضيفت {0} رفوف من Fences."),
    ("RestoreDesktop", "Restore desktop", "استعادة سطح المكتب"),
    (
        "RestoreDesktopAsk",
        "Put every icon back on the desktop and remove all shelves?",
        "إعادة كل الأيقونات إلى سطح المكتب وإزالة كل الرفوف؟",
    ),
    ("Settings", "Settings", "الإعدادات"),
    ("Exit", "Exit", "خروج"),
    ("Version", "Version {0}", "الإصدار {0}"),
    ("CheckForUpdates", "Check for updates", "التحقق من التحديثات"),
    (
        "FencesRunning",
        "Stardock Fences is running. Shelves and Fences both move desktop icons, so close Fences before using Shelves.",
        "برنامج Stardock Fences يعمل. كلاهما ينقل أيقونات سطح المكتب، لذا أغلق Fences قبل استخدام الرفوف.",
    ),
    ("ExplorerMissing", "Waiting for the desktop…", "في انتظار سطح المكتب…"),
    ("MissingItems", "{0} shelved icons are no longer on the desktop.", "{0} من أيقونات الرفوف لم تعد على سطح المكتب."),
    (
        "AutoArrangeOff",
        "Auto arrange was turned off on the desktop so shelves can hide icons. It comes back when Shelves exits.",
        "أُوقف الترتيب التلقائي لسطح المكتب كي تتمكن الرفوف من إخفاء الأيقونات، ويعود عند الخروج.",
    ),
    ("General", "General", "عام"),
    ("Appearance", "Appearance", "المظهر"),
    ("RollUpPage", "Roll up", "الطي"),
    ("Updates", "Updates", "التحديثات"),
    ("About", "About", "حول"),
    ("StartWithWindows", "Start with Windows", "التشغيل مع ويندوز"),
    ("Language", "Language", "اللغة"),
    ("LangAuto", "Windows", "لغة ويندوز"),
    ("DesktopMenu", "Add \"New shelf\" to the desktop's right-click menu", "إضافة \"رف جديد\" إلى قائمة سطح المكتب"),
    (
        "DesktopMenuFailed",
        "The desktop menu entry needs administrator rights, and Windows did not give them. Nothing was changed.",
        "يحتاج عنصر قائمة سطح المكتب إلى صلاحيات المسؤول، ولم يمنحها ويندوز. لم يتغير شيء.",
    ),
    ("DrawDesktop", "Shelves draws the desktop icons", "الرفوف ترسم أيقونات سطح المكتب"),
    ("ShowGridSlots", "Show grid slots while moving icons", "إظهار خانات الشبكة أثناء نقل الأيقونات"),
    ("AlignToGrid", "Align icons to grid", "محاذاة الأيقونات إلى الشبكة"),
    ("DoubleClickHides", "Double-click the desktop to hide everything", "النقر المزدوج على سطح المكتب يخفي كل شيء"),
    ("Opacity", "Opacity (%)", "العتامة (%)"),
    ("ShelfColor", "Color", "اللون"),
    ("ShelfOpacity", "Opacity", "العتامة"),
    ("UseDefault", "Same as all shelves", "مثل كل الرفوف"),
    ("CustomColor", "Custom…", "مخصص…"),
    ("ThemeColor", "Theme", "لون السمة"),
    ("ColorSlate", "Slate", "رمادي أزرق"),
    ("ColorIndigo", "Indigo", "نيلي"),
    ("ColorTeal", "Teal", "أزرق مخضر"),
    ("ColorForest", "Forest", "أخضر"),
    ("ColorWine", "Wine", "خمري"),
    ("ColorAmber", "Amber", "كهرماني"),
    ("ColorRose", "Rose", "وردي"),
    ("ColorSnow", "Snow", "أبيض"),
    ("ColorBlack", "Black", "أسود"),
    ("CornerRadius", "Corner radius (px)", "استدارة الزوايا (بكسل)"),
    ("TitleAlign", "Title", "العنوان"),
    ("AlignLeft", "Start", "البداية"),
    ("AlignCenter", "Center", "الوسط"),
    ("AlignRight", "End", "النهاية"),
    ("LabelLines", "Label lines", "أسطر التسمية"),
    ("DefaultIconSize", "Icon size for new shelves", "حجم الأيقونات للرفوف الجديدة"),
    ("HoverToPeek", "Hover over a rolled-up shelf to open it", "فتح الرف المطوي عند مرور المؤشر"),
    ("AnimateRoll", "Animate rolling up", "تحريك الطي"),
    ("HoverDelay", "Open after (ms)", "الفتح بعد (مللي ثانية)"),
    ("LeaveDelay", "Roll up after leaving (ms)", "الطي بعد المغادرة (مللي ثانية)"),
    ("AutoCheck", "Check for updates automatically", "التحقق من التحديثات تلقائيًا"),
    ("CheckNow", "Check now", "تحقق الآن"),
    ("CheckingUpdates", "Checking for updates…", "جارٍ البحث عن تحديثات…"),
    ("UpdateDownloading", "Downloading {0}: {1}", "جارٍ تنزيل {0}: {1}"),
    ("UpdateVerifying", "Checking the download…", "جارٍ التحقق من التنزيل…"),
    ("UpdateRestarting", "Restarting into {0}…", "جارٍ إعادة التشغيل إلى {0}…"),
    ("UpToDate", "You're on the latest version ({0}).", "لديك أحدث إصدار ({0})."),
    ("UpdateAvailable", "Version {0} is available. Click to install.", "الإصدار {0} متاح. انقر للتثبيت."),
    ("UpdateFailed", "Couldn't install the update. Opening the download page.", "تعذر تثبيت التحديث. سيتم فتح صفحة التنزيل."),
    ("UpdateCheckFailed", "Couldn't check for updates.", "تعذر التحقق من التحديثات."),
    ("Updated", "Updated to version {0}.", "تم التحديث إلى الإصدار {0}."),
    ("GitHubRepo", "GitHub page", "صفحة GitHub"),
    ("ReleaseNotes", "Release notes", "ملاحظات الإصدار"),
    (
        "AboutText",
        "Group your desktop icons into shelves that roll up, on any edge of the screen.",
        "رتّب أيقونات سطح المكتب في رفوف تنطوي، على أي حافة من الشاشة.",
    ),
    ("SnapshotsPage", "Snapshots", "اللقطات"),
    (
        "SnapshotsHint",
        "Shelves saves the layout every day and before updates, and keeps the last 10.",
        "تحفظ الرفوف الترتيب كل يوم وقبل التحديثات، وتحتفظ بآخر 10 لقطات.",
    ),
    ("Restore", "Restore", "استعادة"),
    ("Delete", "Delete", "حذف"),
];

impl L {
    /// C# `L.Ar`: true when the UI is Arabic.
    pub fn ar() -> bool {
        AR.with(|a| a.get())
    }
    /// C# `L.Ar = value`.
    pub fn set_ar(v: bool) {
        AR.with(|a| a.set(v));
    }
    /// C# `L.T(key)`: the text in the current language, or the key itself when it is not in the table.
    pub fn t(key: &str) -> String {
        match D.iter().find(|(k, _, _)| *k == key) {
            Some((_, en, ar)) => if L::ar() { ar } else { en }.to_string(),
            None => key.to_string(),
        }
    }
    /// C# `L.F(key, args)`: `string.Format(T(key), args)` (`{0}`, `{1}`... and `{{`/`}}` escapes).
    pub fn f(key: &str, args: &[&dyn Display]) -> String {
        format_composite(&L::t(key), args)
    }
    /// C# `L.Size(bytes)`: "512 B", "1.5 KB", "32.8 MB" in binary units.
    pub fn size(bytes: i64) -> String {
        const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
        let mut v = bytes.max(0) as f64;
        let mut u = 0;
        while v >= 1024.0 && u < UNITS.len() - 1 {
            v /= 1024.0;
            u += 1;
        }
        if u == 0 {
            return format!("{bytes} B");
        }
        // .NET custom formats "0.##", "0.#", "0": round half away from zero, trailing zeros dropped.
        let decimals = if v < 10.0 {
            2
        } else if v < 100.0 {
            1
        } else {
            0
        };
        let scale = 10f64.powi(decimals);
        let r = (v * scale).round() / scale;
        let mut s = format!("{:.*}", decimals as usize, r);
        if s.contains('.') {
            s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        }
        format!("{s} {}", UNITS[u])
    }
    /// C# `L.Apply(setting)`: Arabic for "ar", or for "" when Windows' UI language is Arabic.
    pub fn apply(setting: &str) {
        let windows_arabic = unsafe { GetUserDefaultUILanguage() } & 0x3FF == 0x01;
        L::set_ar(setting == "ar" || (setting.is_empty() && windows_arabic));
    }
    /// C# `time.ToString("g", L.Culture)`: short date and short time in the UI culture (`L.Culture` is ar-EG when
    /// Arabic, else en-US; its only use was this format, so it has no Rust counterpart). `L.Culture` came from
    /// `CultureInfo.GetCultureInfo` (no user overrides) and .NET 10 reads ICU, so the two patterns are fixed and written
    /// out here rather than asked of Windows' NLS (which pads ar-EG to `dd/MM/yyyy hh:mm` and applies user overrides):
    /// en-US `M/d/yyyy h:mm tt` ("12/16/2026 3:04 AM"); ar-EG `d\u{200F}/M\u{200F}/yyyy h:mm tt` whose `/` is the
    /// date separator `\u{200F}/`, so each separator comes out as RLM RLM `/`, with AM/PM `ص`/`م` and Latin digits
    /// (.NET never substitutes native digits).
    pub fn format_g(t: DateTime) -> String {
        let (sep, am, pm) = if L::ar() { ("\u{200F}\u{200F}/", "\u{0635}", "\u{0645}") } else { ("/", "AM", "PM") };
        let h12 = match t.hour() % 12 {
            0 => 12,
            h => h,
        };
        let tt = if t.hour() < 12 { am } else { pm };
        let (first, second) = if L::ar() { (t.day(), t.month()) } else { (t.month(), t.day()) };
        format!("{first}{sep}{second}{sep}{:04} {h12}:{:02} {tt}", t.year(), t.minute())
    }
}

/// .NET composite formatting for `{n}` placeholders (no alignment or format strings: the table has none).
pub fn format_composite(format: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(format.len() + 16);
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut idx = String::new();
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    idx.push(d);
                }
                match idx.trim().parse::<usize>().ok().and_then(|i| args.get(i)) {
                    Some(a) => out.push_str(&a.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(&idx);
                        out.push('}');
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_falls_back_to_the_key() {
        L::set_ar(false);
        assert_eq!(L::t("AppName"), "Shelves");
        assert_eq!(L::t("NoSuchKey"), "NoSuchKey");
        L::set_ar(true);
        assert_eq!(L::t("AppName"), "\u{0627}\u{0644}\u{0631}\u{0641}\u{0648}\u{0641}");
        L::set_ar(false);
    }

    #[test]
    fn composite_formatting() {
        assert_eq!(format_composite("Move to {0}", &[&"Bin"]), "Move to Bin");
        assert_eq!(format_composite("{1}-{0} {{x}}", &[&1, &"a"]), "a-1 {x}");
        assert_eq!(format_composite("{3}", &[&1]), "{3}");
        L::set_ar(false);
        assert_eq!(L::f("DropMove", &[&"Recycle Bin"]), "Move to Recycle Bin");
    }

    #[test]
    fn sizes_like_dotnet() {
        assert_eq!(L::size(512), "512 B");
        assert_eq!(L::size(1536), "1.5 KB");
        assert_eq!(L::size(1024), "1 KB");
        assert_eq!(L::size(34_393_293), "32.8 MB");
        assert_eq!(L::size(200 * 1024), "200 KB");
        assert_eq!(L::size(-5), "-5 B");
    }

    /// Expected strings printed by .NET 10 (`DateTime.ToString("g", CultureInfo.GetCultureInfo(..))`, ICU).
    #[test]
    fn general_date_like_dotnet() {
        let at = |y, mo, d, h, mi| DateTime::new(y, mo, d, h, mi, 5).unwrap();
        L::set_ar(false);
        assert_eq!(L::format_g(at(2026, 12, 16, 3, 4)), "12/16/2026 3:04 AM");
        assert_eq!(L::format_g(at(2026, 1, 2, 15, 30)), "1/2/2026 3:30 PM");
        assert_eq!(L::format_g(at(2026, 11, 25, 0, 0)), "11/25/2026 12:00 AM");
        assert_eq!(L::format_g(at(2026, 7, 9, 12, 59)), "7/9/2026 12:59 PM");
        L::set_ar(true);
        assert_eq!(L::format_g(at(2026, 12, 16, 3, 4)), "16\u{200F}\u{200F}/12\u{200F}\u{200F}/2026 3:04 \u{0635}");
        assert_eq!(L::format_g(at(2026, 1, 2, 15, 30)), "2\u{200F}\u{200F}/1\u{200F}\u{200F}/2026 3:30 \u{0645}");
        assert_eq!(L::format_g(at(2026, 11, 25, 0, 0)), "25\u{200F}\u{200F}/11\u{200F}\u{200F}/2026 12:00 \u{0635}");
        assert_eq!(L::format_g(at(2026, 7, 9, 12, 59)), "9\u{200F}\u{200F}/7\u{200F}\u{200F}/2026 12:59 \u{0645}");
        L::set_ar(false);
    }

    #[test]
    fn every_key_is_unique() {
        let mut keys: Vec<&str> = D.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }
}
