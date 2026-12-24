//! `cargo xtask po`: extract the translatable strings into po/baleine.pot,
//! merge them into po/<lang>.po and check the translations.
//!
//! The .po files are the translations themselves: edit them with any PO
//! editor (Gtranslator, Poedit, Lokalize) or a text editor. To add a language,
//! `msginit -i po/baleine.pot -l <lang> -o po/<lang>.po --no-translator`,
//! then add it to po/LINGUAS.
//!
//! Sources: the Rust code (gettext and ngettext calls), the desktop entry
//! and the AppStream metainfo (data/*.in, merged back by msgfmt at install
//! time).

use crate::{fail, output, read, root, run as run_cmd, temp_dir, write};
use std::path::Path;

const BUGS: &str = "https://github.com/MrArnaudMichel/baleine/issues";
const DATA_FILES: [&str; 2] = [
    "data/fr.arnaudmichel.baleine.desktop.in",
    "data/fr.arnaudmichel.baleine.metainfo.xml.in",
];
/// Strings passed to gettext() through a variable (plurals in src/format.rs,
/// disk usage categories), which xgettext cannot find.
const EXTRA: [&str; 11] = [
    "{} minute ago", "{} minutes ago", "{} hour ago", "{} hours ago", "{} day ago",
    "{} days ago", "{} month ago", "{} months ago", "{} year ago", "{} years ago",
    "Build cache",
];

pub fn run() {
    let root = root();
    let pot = extract(&root);
    let ids: Vec<String> = parse(&pot).into_iter().map(|e| e.id).filter(|i| !i.is_empty()).collect();
    write(&root.join("po/baleine.pot"), &pot);
    println!("{} strings", ids.len());

    let linguas = read(&root.join("po/LINGUAS"));
    let mut errors = 0;
    for lang in linguas.split_whitespace() {
        let po = format!("po/{lang}.po");
        run_cmd(&root, "msgmerge", &["--quiet", "--update", "--backup=none",
            "--no-fuzzy-matching", &po, "po/baleine.pot"]);
        // Strings no longer in the code: dropped rather than kept as #~.
        run_cmd(&root, "msgattrib", &["--no-obsolete", "--no-wrap", "-o", &po, &po]);
        errors += check(&root, lang, &po);
    }
    if errors > 0 {
        fail(&format!("{errors} translation errors"));
    }
}

/// Run xgettext on a copy: gettext 1.0 queries git for mtimes and fails in
/// repositories without commits.
fn extract(root: &Path) -> String {
    let tmp = temp_dir("po");
    copy_dir(&root.join("src"), &tmp.join("src"));
    for f in DATA_FILES {
        write(&tmp.join(f), &read(&root.join(f)));
    }
    let mut rust: Vec<String> = Vec::new();
    list_rs(&tmp, &tmp.join("src"), &mut rust);
    rust.sort();
    let common = ["--from-code=UTF-8", "--add-comments=Translators", "--add-location=file", "--no-wrap"];
    let mut args: Vec<&str> = vec!["--language=Rust", "--keyword=gettext", "--keyword=ngettext:1,2"];
    args.extend(common);
    args.extend(["-o", "rust.pot"]);
    args.extend(rust.iter().map(String::as_str));
    run_cmd(&tmp, "xgettext", &args);
    // The application name (desktop Name=, metainfo <name translate="no">)
    // is not translated.
    let mut args: Vec<&str> = common.to_vec();
    args.extend(["--keyword", "--keyword=GenericName", "--keyword=Comment", "--keyword=Keywords",
        "-o", "desktop.pot", DATA_FILES[0]]);
    run_cmd(&tmp, "xgettext", &args);
    let mut args: Vec<&str> = common.to_vec();
    args.extend(["-o", "metainfo.pot", DATA_FILES[1]]);
    run_cmd(&tmp, "xgettext", &args);
    run_cmd(&tmp, "msgcat", &["--use-first", "--no-wrap", "-o", "baleine.pot",
        "rust.pot", "desktop.pot", "metainfo.pot"]);
    let mut pot = read(&tmp.join("baleine.pot"));
    let _ = std::fs::remove_dir_all(&tmp);

    // Fill in the header fields msgcat leaves as placeholders.
    pot = pot
        .replace("\"Project-Id-Version: PACKAGE VERSION\\n\"", "\"Project-Id-Version: baleine\\n\"")
        .replace("\"Report-Msgid-Bugs-To: \\n\"", &format!("\"Report-Msgid-Bugs-To: {BUGS}\\n\""));
    let known: Vec<String> = parse(&pot).into_iter().map(|e| e.id).collect();
    for e in EXTRA {
        if !known.iter().any(|k| k == e) {
            pot.push_str(&format!("\nmsgid \"{}\"\nmsgstr \"\"\n", escape(e)));
        }
    }
    pot
}

/// Report untranslated strings and placeholder errors of one language;
/// return the number of errors.
fn check(root: &Path, lang: &str, po: &str) -> usize {
    let text = read(&root.join(po));
    let entries = parse(&text);
    let nplurals = entries
        .iter()
        .find(|e| e.id.is_empty())
        .and_then(|h| h.strs.first())
        .and_then(|h| h.split("nplurals=").nth(1))
        .and_then(|n| n.split(';').next())
        .and_then(|n| n.trim().parse::<usize>().ok())
        .unwrap_or_else(|| fail(&format!("{po}: no Plural-Forms header")));
    let mut errors = 0;
    let mut missing = Vec::new();
    let mut total = 0;
    for e in entries.iter().filter(|e| !e.id.is_empty()) {
        total += 1;
        if e.strs.iter().all(|s| s.is_empty()) {
            missing.push(&e.id);
            continue;
        }
        match &e.plural {
            Some(plural) => {
                if e.strs.len() != nplurals || e.strs.iter().any(|s| s.is_empty()) {
                    println!("  [{lang}] needs {nplurals} plural forms: {:?}", e.id);
                    errors += 1;
                }
                // A form may leave out the count ("The container" for one).
                let allowed = placeholders(plural);
                for form in &e.strs {
                    if placeholders(form).iter().any(|p| !allowed.contains(p)) {
                        println!("  [{lang}] placeholder mismatch: {:?} -> {form:?}", e.id);
                        errors += 1;
                    }
                }
            }
            None => {
                let (mut a, mut b) = (placeholders(&e.id), placeholders(&e.strs[0]));
                a.sort();
                b.sort();
                if a != b {
                    println!("  [{lang}] placeholder mismatch: {:?} -> {:?}", e.id, e.strs[0]);
                    errors += 1;
                }
            }
        }
    }
    println!("{lang}: {}/{total} translated", total - missing.len());
    for m in missing {
        println!("  [{lang}] missing: {m:?}");
    }
    // msgfmt's own checks: format strings, header, plural forms.
    output(root, "msgfmt", &["-c", "-o", "/dev/null", po]);
    errors
}

/// `{}`, `{name}`… in a string.
fn placeholders(s: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = s;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let len = after.chars().take_while(|c| c.is_ascii_lowercase()).count();
        if after[len..].starts_with('}') {
            found.push(format!("{{{}}}", &after[..len]));
            rest = &after[len + 1..];
        } else {
            rest = after;
        }
    }
    found
}

#[derive(Debug, Default)]
struct Entry {
    id: String,
    plural: Option<String>,
    /// msgstr, or msgstr[0..n] for plurals.
    strs: Vec<String>,
}

/// The entries of a PO file, obsolete ones (#~) left out.
fn parse(text: &str) -> Vec<Entry> {
    #[derive(PartialEq)]
    enum Field { None, Ctxt, Id, Plural, Str(usize) }
    let mut entries = Vec::new();
    let mut cur = Entry::default();
    let mut field = Field::None;
    let mut started = false;
    let mut push = |cur: &mut Entry, started: &mut bool| {
        if *started {
            entries.push(std::mem::take(cur));
        }
        *started = false;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            if line.is_empty() {
                push(&mut cur, &mut started);
                field = Field::None;
            }
            continue;
        }
        let (keyword, value) = match line.find('"') {
            Some(i) => (line[..i].trim(), unquote(&line[i..])),
            None => continue,
        };
        match keyword {
            "msgctxt" => {
                push(&mut cur, &mut started);
                field = Field::Ctxt;
            }
            "msgid" => {
                if field != Field::Ctxt {
                    push(&mut cur, &mut started);
                }
                started = true;
                cur.id = value;
                field = Field::Id;
            }
            "msgid_plural" => {
                cur.plural = Some(value);
                field = Field::Plural;
            }
            "" => match field {
                Field::Id => cur.id.push_str(&value),
                Field::Plural => cur.plural.get_or_insert_default().push_str(&value),
                Field::Str(n) => cur.strs[n].push_str(&value),
                _ => {}
            },
            k if k.starts_with("msgstr") => {
                let n = k
                    .strip_prefix("msgstr[")
                    .and_then(|r| r.strip_suffix(']'))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                if cur.strs.len() <= n {
                    cur.strs.resize(n + 1, String::new());
                }
                cur.strs[n] = value;
                field = Field::Str(n);
            }
            _ => {}
        }
    }
    push(&mut cur, &mut started);
    entries
}

fn unquote(quoted: &str) -> String {
    let inner = quoted.trim().trim_start_matches('"').trim_end_matches('"');
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t")
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::create_dir_all(to);
    for entry in std::fs::read_dir(from).unwrap_or_else(|e| fail(&format!("{}: {e}", from.display()))) {
        let path = entry.expect("directory entry").path();
        let dest = to.join(path.file_name().expect("file name"));
        if path.is_dir() {
            copy_dir(&path, &dest);
        } else {
            std::fs::copy(&path, &dest).unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())));
        }
    }
}

fn list_rs(base: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            list_rs(base, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path.strip_prefix(base).expect("under base").display().to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plurals_and_continuations() {
        let po = "msgid \"\"\nmsgstr \"\"\n\"Plural-Forms: nplurals=2; plural=(n > 1);\\n\"\n\n\
                  #: src/a.rs\nmsgid \"{} item\"\nmsgid_plural \"{} items\"\nmsgstr[0] \"{} élément\"\n\
                  msgstr[1] \"{} \"\n\"éléments\"\n\n#~ msgid \"old\"\n#~ msgstr \"vieux\"\n";
        let e = parse(po);
        assert_eq!(e.len(), 2);
        assert!(e[0].strs[0].contains("nplurals=2"));
        assert_eq!(e[1].plural.as_deref(), Some("{} items"));
        assert_eq!(e[1].strs, vec!["{} élément", "{} éléments"]);
    }

    #[test]
    fn finds_placeholders() {
        assert_eq!(placeholders("{n} of {} in {os}, {Bad}"), vec!["{n}", "{}", "{os}"]);
    }
}
