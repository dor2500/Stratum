//! Interface language. English text is the key; `tr` returns the Hebrew text when the
//! interface is Hebrew. Text that is not in the table (paths, file names, numbers) is
//! returned unchanged, so any string can be passed through safely.

use std::sync::atomic::{AtomicBool, Ordering};

static HEBREW: AtomicBool = AtomicBool::new(false);

/// Language setting values stored in the settings file.
pub const LANG_ENGLISH: usize = 1;
pub const LANG_HEBREW: usize = 2;

/// Chooses the interface language: `LANG_AUTO` follows the Windows display language.
pub fn init(setting: usize) {
    let he = match setting {
        LANG_ENGLISH => false,
        LANG_HEBREW => true,
        _ => system_is_hebrew(),
    };
    HEBREW.store(he, Ordering::Relaxed);
}

pub fn system_is_hebrew() -> bool {
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3FF == 0x0D // LANG_HEBREW
}

/// True when the interface is Hebrew (and therefore laid out right to left).
/// Extended style for owned top-level windows: right-to-left in Hebrew.
/// (SetProcessDefaultLayout only covers windows without an owner.)
pub fn layout_ex() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(if he() { 0x0040_0000 } else { 0 })
}

pub fn he() -> bool {
    HEBREW.load(Ordering::Relaxed)
}

/// Translates one exact string, or returns it unchanged.
pub fn t(s: &str) -> &str {
    if !he() {
        return s;
    }
    hebrew(s).unwrap_or(s)
}

/// Translates a whole string; when it is not in the table, translates it line by line,
/// so messages made of fixed lines and file names ("Cannot open:\nC:\x.zip") still work.
pub fn tr(s: &str) -> String {
    if !he() {
        return s.to_string();
    }
    if let Some(h) = hebrew(s) {
        return h.to_string();
    }
    if s.contains('\n') {
        return s
            .split('\n')
            .map(|line| {
                let (body, cr) = line.strip_suffix('\r').map(|b| (b, "\r")).unwrap_or((line, ""));
                format!("{}{cr}", phrases(hebrew(body).unwrap_or(body)))
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    phrases(s)
}

/// Fills `{}` placeholders in order. A translation may use `{0}`, `{1}`, ... to reorder them.
pub fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    // Hebrew writes a one-letter prefix straight onto a word ("בקובץ") but with a
    // hyphen before a number ("ב-14"), so the hyphen is added only when a number follows.
    let push = |out: &mut String, v: &str| {
        let after_prefix = out.chars().last().is_some_and(|c| "בהולמשכ".contains(c))
            && out.chars().rev().nth(1).is_none_or(|c| c.is_whitespace());
        if after_prefix && v.starts_with(|c: char| c.is_ascii_digit()) {
            out.push('-');
        }
        out.push_str(v);
    };
    let mut next = 0usize;
    let mut rest = template;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos + 1..];
        if let Some(end) = tail.find('}') {
            let inner = &tail[..end];
            if inner.is_empty() {
                push(&mut out, args.get(next).map(String::as_str).unwrap_or(""));
                next += 1;
                rest = &tail[end + 1..];
                continue;
            }
            if let Ok(i) = inner.parse::<usize>() {
                push(&mut out, args.get(i).map(String::as_str).unwrap_or(""));
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// `trf!("Found {} file(s)", n)`: translate the template, then fill it.
#[macro_export]
macro_rules! trf {
    ($fmt:literal $(, $arg:expr)* $(,)?) => {
        $crate::i18n::fill($crate::i18n::t($fmt), &[$(format!("{}", $arg)),*])
    };
}

/// Engine error text in the interface language.
pub fn err(e: &stratum_core::Error) -> String {
    use stratum_core::Error;
    match e {
        Error::PasswordRequired => t("This archive is password protected.").into(),
        Error::WrongPassword => t("The password is incorrect.").into(),
        Error::Cancelled => t("The operation was cancelled.").into(),
        Error::Corrupt(d) => fill(t("The archive is corrupt or in an unknown format: {}"), &[phrases(d)]),
        other => phrases(&other.to_string()),
    }
}

/// Replaces known English phrases inside engine messages ("x.txt: CRC error, data is damaged").
pub fn phrases(s: &str) -> String {
    if !he() {
        return s.to_string();
    }
    const P: &[(&str, &str)] = &[
        ("Skipped unsafe path", "דולג על נתיב לא בטוח"),
        ("CRC error, data is damaged", "שגיאת CRC, הנתונים פגומים"),
        ("data is truncated", "הנתונים קטועים"),
        ("size unknown", "הגודל אינו ידוע"),
        ("encrypted entries cannot be rebuilt from a damaged index", "אי אפשר לשחזר קבצים מוצפנים מאינדקס פגום"),
        ("is not supported", "אינה נתמכת"),
        ("compression method", "שיטת הדחיסה"),
        ("Unsupported archive format", "סוג ארכיון שאינו נתמך"),
        ("Unsupported 7z compression method", "שיטת דחיסה של 7z שאינה נתמכת"),
        ("Unsupported 7z version", "גרסת 7z שאינה נתמכת"),
        ("Failed to read TAR", "קריאת TAR נכשלה"),
        ("Corrupt TAR entry", "רשומת TAR פגומה"),
        ("Cannot open RAR volume", "אי אפשר לפתוח חלק של RAR"),
        ("The archive is empty.", "הארכיון ריק."),
        ("Invalid source path", "נתיב מקור לא תקין"),
        ("The archive is damaged", "הארכיון פגום"),
    ];
    let mut out = s.to_string();
    for (en, heb) in P {
        if out.contains(en) {
            out = out.replace(en, heb);
        }
    }
    out
}

/// "1 file" / "5 files" in the interface language.
pub fn count(n: usize, one: &str, many: &str) -> String {
    if !he() {
        return format!("{n} {}", if n == 1 { one } else { many });
    }
    let (s1, sm, one_word) = match one {
        "file" => ("קובץ אחד", "קבצים", ""),
        "folder" => ("תיקייה אחת", "תיקיות", ""),
        _ => ("", "", one),
    };
    if !one_word.is_empty() {
        return format!("{n} {one_word}");
    }
    if n == 1 {
        s1.into()
    } else {
        format!("{n} {sm}")
    }
}

fn hebrew(s: &str) -> Option<&'static str> {
    Some(match s {
        // ---- main window: menus -------------------------------------------------
        "&File" => "&קובץ",
        "&Commands" => "&פקודות",
        "&Tools" => "&כלים",
        "F&avorites" => "&מועדפים",
        "&Options" => "&אפשרויות",
        "&Help" => "&עזרה",
        "&Open archive...\tCtrl+O" => "&פתח ארכיון...\tCtrl+O",
        "Save archive copy &as..." => "&שמור עותק של הארכיון בשם...",
        "C&lose archive" => "&סגור ארכיון",
        "Change &drive...\tCtrl+D" => "החלף &כונן...\tCtrl+D",
        "Change &folder..." => "החלף &תיקייה...",
        "Set default &password...\tCtrl+P" => "קבע &סיסמת ברירת מחדל...\tCtrl+P",
        "&Copy files to clipboard\tCtrl+C" => "&העתק קבצים ללוח\tCtrl+C",
        "Pas&te files from clipboard\tCtrl+V" => "ה&דבק קבצים מהלוח\tCtrl+V",
        "Copy full &names to clipboard" => "העתק &שמות מלאים ללוח",
        "Select a&ll\tCtrl+A" => "בחר ה&כול\tCtrl+A",
        "Select &group\tGray +" => "בחר &קבוצה\tGray +",
        "D&eselect group\tGray -" => "בטל בחירת ק&בוצה\tGray -",
        "&Invert selection\tGray *" => "ה&פוך בחירה\tGray *",
        "E&xit\tAlt+F4" => "י&ציאה\tAlt+F4",
        "&Add files to archive\tAlt+A" => "&הוסף קבצים לארכיון\tAlt+A",
        "&Extract to the specified folder\tAlt+E" => "&חלץ לתיקייה שתבחר\tAlt+E",
        "&Test archived files\tAlt+T" => "&בדוק את הקבצים בארכיון\tAlt+T",
        "&View file\tAlt+V" => "הצג &קובץ\tAlt+V",
        "&Delete files\tDel" => "&מחק קבצים\tDel",
        "&Rename files\tF2" => "&שנה שם\tF2",
        "&Rename\tF2" => "&שנה שם\tF2",
        "Extract &without confirmation\tAlt+W" => "חלץ &ללא אישור\tAlt+W",
        "Add archive co&mment\tAlt+M" => "הוסף &הערה לארכיון\tAlt+M",
        "&Wizard\tAlt+Z" => "&אשף\tAlt+Z",
        "Scan archive for &viruses\tAlt+D" => "סרוק את הארכיון ל&וירוסים\tAlt+D",
        "&Convert archives\tAlt+Q" => "&המר ארכיונים\tAlt+Q",
        "&Repair archive\tAlt+R" => "&תקן ארכיון\tAlt+R",
        "Convert archive to &SFX\tAlt+X" => "המר ארכיון ל-&SFX\tAlt+X",
        "&Find files\tF3" => "&חפש קבצים\tF3",
        "Show &information\tAlt+I" => "הצג &מידע\tAlt+I",
        "&Generate report\tAlt+G" => "&צור דוח\tAlt+G",
        "&Benchmark\tAlt+B" => "&מבחן ביצועים\tAlt+B",
        "&Add to favorites...\tCtrl+F" => "&הוסף למועדפים...\tCtrl+F",
        "&Organize favorites..." => "&ארגן מועדפים...",
        "&Settings...\tCtrl+S" => "&הגדרות...\tCtrl+S",
        "Folder &tree\tCtrl+T" => "&עץ תיקיות\tCtrl+T",
        "&List view" => "&רשימה",
        "&Details" => "&פרטים",
        "&Grid lines" => "&קווי רשת",
        "&File list" => "רשימת ה&קבצים",
        "&Refresh\tF5" => "&רענן\tF5",
        "&Theme" => "&ערכת נושא",
        "&Light" => "&בהירה",
        "&Dark" => "&כהה",
        "&System default" => "&לפי ברירת המחדל של Windows",
        "&Language" => "&שפה",
        "&Help topics\tF1" => "&נושאי עזרה\tF1",
        "Stratum &home page" => "&דף הבית של Stratum",
        "&About Stratum..." => "&אודות Stratum...",
        "Check for &updates..." => "בדוק &עדכונים...",
        // ---- updates ------------------------------------------------------------------
        "Check for &updates" => "בדוק &עדכונים",
        "Check for updates automatically" => "בדוק עדכונים אוטומטית",
        "Checking for updates..." => "בודק עדכונים...",
        "Stratum updates" => "עדכוני Stratum",
        "Stratum {} is available. You have version {}.\n\nDownload and install it now? Stratum will close while the update is installed." => "גרסה {} של Stratum זמינה. הגרסה שלך היא {}.\n\nלהוריד ולהתקין אותה עכשיו? Stratum ייסגר בזמן ההתקנה.",
        "Stratum {} is available. You have version {}.\n\nThis copy of Stratum is portable. Open the download page?" => "גרסה {} של Stratum זמינה. הגרסה שלך היא {}.\n\nהעותק הזה של Stratum הוא נייד. לפתוח את דף ההורדה?",
        "Downloading Stratum {}..." => "מוריד את Stratum {}...",
        "You have the latest version of Stratum ({})." => "יש לך את הגרסה העדכנית ביותר של Stratum ({}).",
        "Could not start the installer:\n{}" => "לא ניתן להפעיל את תוכנית ההתקנה:\n{}",
        "Could not check for updates." => "לא ניתן לבדוק אם יש עדכונים.",
        "Could not download the update." => "לא ניתן להוריד את העדכון.",
        "The answer from GitHub had no version." => "בתשובה מ-GitHub לא הופיעה גרסה.",
        "The latest release has no installer." => "בגרסה האחרונה אין תוכנית התקנה.",
        "The downloaded file is not a program." => "הקובץ שהורד אינו תוכנה.",
        // ---- toolbar and columns ----------------------------------------------------
        "Add" => "הוסף",
        "Extract To" => "חלץ אל",
        "Test" => "בדוק",
        "View" => "הצג",
        "Delete" => "מחק",
        "Find" => "חפש",
        "Wizard" => "אשף",
        "Info" => "מידע",
        "VirusScan" => "סריקה",
        "Comment" => "הערה",
        "Repair" => "תיקון",
        "Name" => "שם",
        "Size" => "גודל",
        "Packed" => "דחוס",
        "Type" => "סוג",
        "Modified" => "שונה",
        "Folder" => "תיקייה",
        "File folder" => "תיקיית קבצים",
        "Text Document" => "מסמך טקסט",
        "File" => "קובץ",
        "{} File" => "קובץ {}",
        // ---- status bar ------------------------------------------------------------
        "Total {} and {} bytes in {}" => "סך הכול {} ו{} בתים ב{}",
        "Total {} bytes in {}" => "סך הכול {} בתים ב{}",
        "Selected {}, {} bytes" => "נבחרו {}, {} בתים",
        "{} and {}" => "{} ו{}",
        ", solid" => ", רציף",
        ", ratio {}%" => ", יחס {}%",
        // ---- main window messages ---------------------------------------------------
        "Remove Stratum and its Explorer integration from this PC?" => "להסיר את Stratum ואת השילוב שלו ב-Explorer מהמחשב?",
        "Uninstall Stratum" => "הסרת Stratum",
        "Stratum has been removed." => "Stratum הוסר.",
        "Select folder" => "בחר תיקייה",
        "Select group" => "בחר קבוצה",
        "Deselect group" => "בטל בחירת קבוצה",
        "File masks (for example *.txt;*.doc):" => "מסכות קבצים (למשל ‎*.txt;*.doc‎):",
        "Organize favorites" => "ארגון מועדפים",
        "Cannot find {}" => "לא נמצא: {}",
        "Cannot find \"{}\"." => "לא נמצא \"{}\".",
        "The password is incorrect. Enter password for the encrypted file:" => "הסיסמה שגויה. הזן סיסמה לקובץ המוצפן:",
        "Enter password for the encrypted file:" => "הזן סיסמה לקובץ המוצפן:",
        "Default password for this archive:" => "סיסמת ברירת מחדל לארכיון זה:",
        "Add {} to {}?" => "להוסיף את {} אל {}?",
        "Adding" => "מוסיף",
        "{} archives are read-only. Stratum can extract them, but the format does not allow changing them." => "ארכיוני {} הם לקריאה בלבד. Stratum יכול לחלץ אותם, אבל הפורמט לא מאפשר לשנות אותם.",
        "Select files to add to the archive" => "בחר קבצים להוספה לארכיון",
        "Select files to archive" => "בחר קבצים לדחיסה",
        "The SFX module is missing:" => "מודול ה-SFX חסר:",
        "Creating archive" => "יוצר ארכיון",
        "Extracting from {}" => "מחלץ מתוך {}",
        "Testing archives" => "בודק ארכיונים",
        "{} selected items" => "{} פריטים שנבחרו",
        "Delete files" => "מחיקת קבצים",
        "Do you wish to delete {} from the archive?" => "האם למחוק את {} מהארכיון?",
        "Deleting" => "מוחק",
        "Rename" => "שינוי שם",
        "New name:" => "שם חדש:",
        "Renaming" => "משנה שם",
        "Updating archive comment" => "מעדכן את הערת הארכיון",
        "{} (all folders)" => "{} (כל התיקיות)",
        "Scanning for viruses" => "סורק לאיתור וירוסים",
        "Microsoft Defender is scanning {}" => "Microsoft Defender סורק את {}",
        "Scan archive for viruses" => "סריקת הארכיון לאיתור וירוסים",
        "No threats were found in" => "לא נמצאו איומים בקובץ",
        "Threats found" => "נמצאו איומים",
        "Microsoft Defender found threats in" => "Microsoft Defender מצא איומים בקובץ",
        "Microsoft Defender (MpCmdRun.exe) was not found on this PC." => "Microsoft Defender ‏(MpCmdRun.exe) לא נמצא במחשב זה.",
        "Converting archives" => "ממיר ארכיונים",
        "Repair archive" => "תיקון ארכיון",
        "Stratum will rebuild" => "Stratum יבנה מחדש את",
        "and save what it recovers as" => "וישמור את מה שישוחזר בשם",
        "Continue?" => "להמשיך?",
        "Repairing archive" => "מתקן ארכיון",
        "Creating SFX archive" => "יוצר ארכיון SFX",
        "Convert archive to SFX" => "המרת ארכיון ל-SFX",
        "Created the self-extracting archive" => "נוצר הארכיון החולץ את עצמו",
        "({} bytes)" => "({} בתים)",
        "Benchmark" => "מבחן ביצועים",
        "Speed of the Stratum engine on 32 MB of generated data, using one thread:" => "מהירות המנוע של Stratum על 32MB של נתונים שנוצרו, בתהליכון אחד:",
        "    Compression: {} MB/s    Decompression: {} MB/s    Ratio: {}%" => "    דחיסה: {} MB/s    פריסה: {} MB/s    יחס: {}%",
        "Add to favorites" => "הוספה למועדפים",
        "Folder or archive to add to favorites:" => "תיקייה או ארכיון להוספה למועדפים:",
        "Extracting files" => "מחלץ קבצים",
        "Internal error: the operation stopped unexpectedly." => "שגיאה פנימית: הפעולה נעצרה באופן בלתי צפוי.",
        "Test archived files" => "בדיקת הקבצים בארכיון",
        "Diagnostic messages" => "הודעות אבחון",
        "No errors found.\n\nTested {} file(s), {} bytes." => "לא נמצאו שגיאות.\n\nנבדקו {} קבצים, {} בתים.",
        "Convert archives" => "המרת ארכיונים",
        "Converted {} archive(s):\n\n{}" => "הומרו {} ארכיונים:\n\n{}",
        "The archive index was damaged, so Stratum scanned the file data." => "האינדקס של הארכיון היה פגום, לכן Stratum סרק את נתוני הקובץ.",
        "Every entry was read and checked." => "כל הרשומות נקראו ונבדקו.",
        "{}\n\nRecovered {} item(s) into\n{}" => "{}\n\nשוחזרו {} פריטים אל\n{}",
        "\n\nCould not recover {}:\n{}" => "\n\nלא ניתן היה לשחזר {}:\n{}",
        "Restart Stratum now to switch the language?" => "להפעיל מחדש את Stratum עכשיו כדי להחליף שפה?",
        // ---- engine errors ------------------------------------------------------------
        "This archive is password protected." => "הארכיון מוגן בסיסמה.",
        "The password is incorrect." => "הסיסמה שגויה.",
        "The operation was cancelled." => "הפעולה בוטלה.",
        "The archive is corrupt or in an unknown format: {}" => "הארכיון פגום או בפורמט לא מוכר: {}",
        // ---- file pickers ---------------------------------------------------------------
        "Archives" => "ארכיונים",
        "All files" => "כל הקבצים",
        // ---- password -------------------------------------------------------------------
        "Enter password for:" => "הזן סיסמה עבור:",
        "Enter password" => "הזנת סיסמה",
        "Show password" => "הצג סיסמה",
        "&Enter password" => "&הזן סיסמה",
        "&Reenter password for verification" => "הזן את הסיסמה &שוב לאימות",
        "&Show password" => "ה&צג סיסמה",
        "Encrypt file &names" => "הצפן את &שמות הקבצים",
        "The passwords do not match." => "הסיסמאות אינן תואמות.",
        // ---- common buttons -------------------------------------------------------------
        "OK" => "אישור",
        "Cancel" => "ביטול",
        "Yes" => "כן",
        "No" => "לא",
        "Close" => "סגור",
        "Browse..." => "עיון...",
        "B&rowse..." => "&עיון...",
        "Yes to All" => "כן לכולם",
        "No to All" => "לא לכולם",
        // ---- Archive name and parameters ------------------------------------------------
        "Archive name and parameters" => "שם הארכיון והגדרותיו",
        "Please enter an archive name." => "נא להזין שם לארכיון.",
        "Set &password... (on)" => "קבע &סיסמה... (פעיל)",
        "Set &password..." => "קבע &סיסמה...",
        "&Archive name" => "&שם הארכיון",
        "Archive format" => "פורמט הארכיון",
        "Compression &method" => "&שיטת דחיסה",
        "Split to &volumes, size" => "פצל ל&חלקים, בגודל",
        "Archiving options" => "אפשרויות דחיסה",
        "&Delete files after archiving" => "&מחק את הקבצים אחרי הדחיסה",
        "Create SF&X archive" => "צור ארכיון &SFX",
        "Create &solid archive" => "צור ארכיון &רציף",
        "&Test archived files" => "&בדוק את הקבצים בארכיון",
        "Files to e&xclude" => "קבצים שלא &ייכללו",
        "Co&mment..." => "&הערה...",
        "Store" => "אחסון בלבד",
        "Fastest" => "המהירה ביותר",
        "Fast" => "מהירה",
        "Normal" => "רגילה",
        "Good" => "טובה",
        "Best" => "הטובה ביותר",
        // ---- Extraction path and options ------------------------------------------------
        "Extraction path and options" => "נתיב החילוץ ואפשרויותיו",
        "Please enter a destination folder." => "נא להזין תיקיית יעד.",
        "Select destination folder" => "בחר תיקיית יעד",
        "Destination path:" => "נתיב היעד:",
        "Overwrite mode" => "מצב החלפה",
        "Ask before overwrite" => "שאל לפני החלפה",
        "Overwrite without prompt" => "החלף ללא שאלה",
        "Skip existing files" => "דלג על קבצים קיימים",
        "Rename automatically" => "שנה שם אוטומטית",
        "Show files in Explorer after extraction" => "הצג את הקבצים ב-Explorer אחרי החילוץ",
        "Keep broken files" => "שמור קבצים פגומים",
        // ---- info, comment, replace, progress ---------------------------------------------
        "Archive: {}\r\nFormat: {}\r\nPhysical size: {} bytes ({} volume(s))\r\nFiles: {}, Folders: {}\r\nTotal size: {} bytes\r\nPacked size: {} bytes (Ratio: {})\r\nSolid: {}\r\nEncrypted headers: {}\r\nComment:\r\n{}" =>
            "ארכיון: {}\r\nפורמט: {}\r\nגודל פיזי: {} בתים (חלקים: {})\r\nקבצים: {}, תיקיות: {}\r\nגודל כולל: {} בתים\r\nגודל דחוס: {} בתים (יחס: {})\r\nרציף: {}\r\nכותרות מוצפנות: {}\r\nהערה:\r\n{}",
        "(none)" => "(אין)",
        "Archive information" => "מידע על הארכיון",
        "Archive comment" => "הערת הארכיון",
        "unknown" => "לא ידוע",
        "The following file already exists:\n{}\n\nExisting size: {} bytes\nWith new file: {} bytes (modified: {})" =>
            "הקובץ הבא כבר קיים:\n{}\n\nגודל הקובץ הקיים: {} בתים\nהקובץ החדש: {} בתים (שונה: {})",
        "Confirm file replace" => "אישור החלפת קובץ",
        "&Resume" => "ה&משך",
        "&Pause" => "ה&שהה",
        "Elapsed time  {}      Remaining time  {}" => "זמן שעבר  {}      זמן שנותר  {}",
        "Working..." => "עובד...",
        // ---- tool dialogs -------------------------------------------------------------------
        "Find files" => "חיפוש קבצים",
        "Searching..." => "מחפש...",
        "Found {} file(s)" => "נמצאו {} קבצים",
        "Search in: {}" => "חפש ב: {}",
        "File names to find" => "שמות קבצים לחיפוש",
        "String to find" => "טקסט לחיפוש",
        "Match case" => "התאם רישיות",
        "Search in subfolders" => "חפש בתיקיות משנה",
        "&Find" => "&חפש",
        "&Go to file" => "&עבור לקובץ",
        "Wizard: select operation" => "אשף: בחירת פעולה",
        "Welcome to the Stratum wizard. It walks you through the most common\r\narchive tasks. Please select the operation to perform:" =>
            "ברוכים הבאים לאשף של Stratum. הוא ילווה אותך בפעולות הנפוצות ביותר\r\nעל ארכיונים. בחר את הפעולה שברצונך לבצע:",
        "&Unpack an archive" => "&פרוס ארכיון",
        "&Create a new archive" => "&צור ארכיון חדש",
        "&Add files to an existing archive" => "&הוסף קבצים לארכיון קיים",
        "&Next >" => "ה&בא",
        "Default extraction folder" => "תיקיית חילוץ ברירת מחדל",
        "Settings" => "הגדרות",
        "Associate Stratum with" => "שייך את Stratum לסוגים",
        "Select all" => "בחר הכול",
        "Clear all" => "נקה הכול",
        "Shell integration" => "שילוב ב-Windows",
        "Context menu items\r\nin Explorer" => "פריטים בתפריט\r\nההקשר של Explorer",
        "Adds Open, Extract files, Extract Here, Extract to <folder> and Add to archive to the Explorer right-click menu." =>
            "מוסיף לתפריט הקליק הימני של Explorer את הפקודות פתח, חלץ קבצים, חלץ לכאן, חלץ לתיקייה והוסף לארכיון.",
        "Interface" => "ממשק",
        "Show folder tree" => "הצג עץ תיקיות",
        "Show grid lines in file list" => "הצג קווי רשת ברשימת הקבצים",
        "Theme" => "ערכת נושא",
        "Language" => "שפה",
        "Light" => "בהירה",
        "Dark" => "כהה",
        "System default" => "לפי Windows",
        "Automatic" => "אוטומטית",
        "Compression defaults" => "ברירות מחדל לדחיסה",
        "Format" => "פורמט",
        "Method" => "שיטה",
        "Paths" => "נתיבים",
        "Extract to" => "חלץ אל",
        "Please enter the name of the .exe to create." => "נא להזין את שם קובץ ה-exe שייווצר.",
        "SFX archive name" => "שם ארכיון ה-SFX",
        "SFX options" => "אפשרויות SFX",
        "Title" => "כותרת",
        "Text to display" => "טקסט להצגה",
        "Path to extract" => "נתיב לחילוץ",
        "Empty: next to the .exe. %VARIABLES% are allowed." => "ריק: ליד קובץ ה-exe. מותר להשתמש ב-%VARIABLES%.",
        "Run after extraction" => "הפעל אחרי החילוץ",
        "Hide the window (silent mode)" => "הסתר את החלון (מצב שקט)",
        "Overwrite existing files without asking" => "החלף קבצים קיימים בלי לשאול",
        "Folder for converted archives" => "תיקייה לארכיונים שהומרו",
        "Archives to convert" => "ארכיונים להמרה",
        "Compression" => "דחיסה",
        "Password" => "סיסמה",
        "(empty: next to each archive)" => "(ריק: ליד כל ארכיון)",
        "Delete original archives" => "מחק את הארכיונים המקוריים",
        "&Delete" => "&מחק",
        "About Stratum" => "אודות Stratum",
        "Version {}  (64-bit)" => "גרסה {}  (64 סיביות)",
        "A fast archive manager for Windows, written in Rust.\r\n\r\nCreates ZIP, 7Z, TAR, TAR.GZ and TAR.XZ archives and self-extracting .exe files. Opens and extracts RAR / RAR5, 7Z, ZIP, TAR, GZ, BZ2, XZ and split volumes.\r\n\r\nFree software under the MIT licence." =>
            "מנהל ארכיונים מהיר ל-Windows, כתוב ב-Rust.\r\n\r\nיוצר ארכיונים מסוג ZIP, 7Z, TAR, TAR.GZ, TAR.XZ וקובצי exe שחולצים את עצמם.\r\nפותח וחולץ ארכיונים מסוג RAR, RAR5, 7Z, ZIP, TAR, GZ, BZ2, XZ, כולל ארכיונים מפוצלים.\r\n\r\nתוכנה חופשית ברישיון MIT.",
        "&Home page" => "&דף הבית",
        // ---- Explorer menu -----------------------------------------------------------------
        "Open with Stratum" => "פתח באמצעות Stratum",
        "Extract files..." => "חלץ קבצים...",
        "Extract here" => "חלץ לכאן",
        "Extract to folder" => "חלץ לתיקייה",
        "Add to archive..." => "הוסף לארכיון...",
        "Stratum archive manager" => "מנהל הארכיונים Stratum",
        // ---- report ---------------------------------------------------------------------
        "Stratum report" => "דוח Stratum",
        "Archive" => "ארכיון",
        "Files" => "קבצים",
        "Total size" => "גודל כולל",
        "Packed size" => "גודל דחוס",
        "Archive size" => "גודל הארכיון",
        "{} bytes in {} volume(s)" => "{} בתים (חלקים: {})",
        "{} bytes" => "{} בתים",
        "Contents" => "תוכן",
        "CRC32" => "CRC32",
        "Generated by Stratum {} on {}" => "נוצר על ידי Stratum {} בתאריך {}",
        _ => return None,
    })
}
