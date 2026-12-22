#!/usr/bin/env python3
"""Extract translatable strings and regenerate po/baleine.pot and po/<lang>.po.

Sources: the Rust code (gettext() calls), the desktop entry and the AppStream
metainfo (data/*.in, merged back by msgfmt at install time).

Translations live in build-aux/translations/<lang>.py, one dict per language:
    PLURAL_FORMS = "nplurals=2; plural=(n != 1);"
    TRANSLATIONS = {"English msgid": "translation", ...}
Strings from ngettext() are keyed by their singular and take a list with one
form per plural form of the language:
    "{} item": ["{} élément", "{} éléments"],

Strings passed to gettext() through a variable (plurals in src/format.rs,
disk usage categories) cannot be found by xgettext and are listed in EXTRA.
"""

import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True  # no __pycache__ next to the translation files

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TRANSLATIONS_DIR = os.path.join(ROOT, "build-aux", "translations")
BUGS = "https://github.com/MrArnaudMichel/baleine/issues"
TEAMS = {"de": "German", "es": "Spanish", "fr": "French", "zh_CN": "Chinese (simplified)"}
DATA_FILES = ["data/fr.arnaudmichel.baleine.desktop.in", "data/fr.arnaudmichel.baleine.metainfo.xml.in"]

EXTRA = [
    "{} minute ago", "{} minutes ago", "{} hour ago", "{} hours ago", "{} day ago", "{} days ago",
    "{} month ago", "{} months ago", "{} year ago", "{} years ago", "Build cache",
]

PLACEHOLDER = re.compile(r"\{[a-z]*\}")


def po_escape(s: str) -> str:
    return s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t")


def po_unescape(s: str) -> str:
    return bytes(s, "utf-8").decode("unicode_escape").encode("latin-1").decode("utf-8")


def load_languages() -> dict:
    langs = {}
    for name in sorted(os.listdir(TRANSLATIONS_DIR)):
        if not name.endswith(".py") or name.startswith("_"):
            continue
        lang = name[:-3]
        spec = importlib.util.spec_from_file_location(f"translations_{lang}", os.path.join(TRANSLATIONS_DIR, name))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        langs[lang] = (mod.PLURAL_FORMS, mod.TRANSLATIONS)
    return langs


def extract() -> str:
    # Run xgettext on a copy: gettext 1.0 queries git for mtimes and fails in
    # repositories without commits.
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copytree(os.path.join(ROOT, "src"), os.path.join(tmp, "src"))
        os.makedirs(os.path.join(tmp, "data"))
        for f in DATA_FILES:
            shutil.copy(os.path.join(ROOT, f), os.path.join(tmp, f))
        rust = sorted(
            os.path.relpath(os.path.join(d, f), tmp)
            for d, _, fs in os.walk(os.path.join(tmp, "src"))
            for f in fs
            if f.endswith(".rs")
        )
        common = ["--from-code=UTF-8", "--add-comments=Translators", "--add-location=file"]
        subprocess.run(["xgettext", "--language=Rust", "--keyword=gettext", "--keyword=ngettext:1,2", *common, "-o", "rust.pot", *rust],
                       cwd=tmp, check=True)
        # The application name (desktop Name=, metainfo <name translate="no">) is not translated.
        desktop = ["--keyword", "--keyword=GenericName", "--keyword=Comment", "--keyword=Keywords"]
        subprocess.run(["xgettext", *common, *desktop, "-o", "desktop.pot", DATA_FILES[0]], cwd=tmp, check=True)
        subprocess.run(["xgettext", *common, "-o", "metainfo.pot", DATA_FILES[1]], cwd=tmp, check=True)
        subprocess.run(["msgcat", "--use-first", "-o", "baleine.pot", "rust.pot", "desktop.pot", "metainfo.pot"], cwd=tmp, check=True)
        pot = open(os.path.join(tmp, "baleine.pot"), encoding="utf-8").read()
    # Fill in the header fields msgcat leaves as placeholders.
    pot = pot.replace('"Project-Id-Version: PACKAGE VERSION\\n"', '"Project-Id-Version: baleine\\n"')
    pot = pot.replace('"Report-Msgid-Bugs-To: \\n"', f'"Report-Msgid-Bugs-To: {BUGS}\\n"')
    return pot


def main() -> None:
    pot = extract()
    def unquote(lines: str) -> str:
        return po_unescape("".join(re.findall(r'"((?:[^"\\]|\\.)*)"', lines)))

    ids = []
    plural_of = {}  # singular msgid -> plural msgid, for ngettext() strings
    for m in re.finditer(r'\nmsgid ((?:".*"\n)+)(?:msgid_plural ((?:".*"\n)+))?msgstr', pot):
        text = unquote(m.group(1))
        if text:
            ids.append(text)
            if m.group(2):
                plural_of[text] = unquote(m.group(2))
    for e in EXTRA:
        if e not in ids:
            ids.append(e)
            pot += f'\nmsgid "{po_escape(e)}"\nmsgstr ""\n'

    os.makedirs(os.path.join(ROOT, "po"), exist_ok=True)
    with open(os.path.join(ROOT, "po", "baleine.pot"), "w", encoding="utf-8") as f:
        f.write(pot)
    print(f"{len(ids)} strings")

    date = re.search(r'"POT-Creation-Date: ([^\\]*)\\n"', pot).group(1)
    langs = load_languages()
    errors = 0
    for lang, (plural_forms, tr) in langs.items():
        nplurals = int(re.search(r"nplurals=(\d+)", plural_forms).group(1))
        out = [
            f"# {lang} translation of Baleine.",
            "# This file is generated by build-aux/update-po.py from",
            f"# build-aux/translations/{lang}.py: edit that file instead.",
            'msgid ""',
            'msgstr ""',
            '"Project-Id-Version: baleine\\n"',
            f'"Report-Msgid-Bugs-To: {BUGS}\\n"',
            f'"POT-Creation-Date: {date}\\n"',
            f'"PO-Revision-Date: {date}\\n"',
            '"Last-Translator: Arnaud Michel\\n"',
            f'"Language-Team: {TEAMS.get(lang, lang)}\\n"',
            f'"Language: {lang}\\n"',
            '"MIME-Version: 1.0\\n"',
            '"Content-Type: text/plain; charset=UTF-8\\n"',
            '"Content-Transfer-Encoding: 8bit\\n"',
            f'"Plural-Forms: {plural_forms}\\n"',
            "",
        ]
        missing = []
        for i in ids:
            if i not in tr:
                missing.append(i)
                continue
            if i in plural_of:
                forms = tr[i]
                if not isinstance(forms, (list, tuple)) or len(forms) != nplurals:
                    print(f"  [{lang}] needs {nplurals} plural forms: {i!r}")
                    errors += 1
                    continue
                # A form may leave out the count ("The container" for one).
                allowed = set(PLACEHOLDER.findall(plural_of[i]))
                for form in forms:
                    if not set(PLACEHOLDER.findall(form)) <= allowed:
                        print(f"  [{lang}] placeholder mismatch: {i!r} -> {form!r}")
                        errors += 1
                out.append(f'msgid "{po_escape(i)}"')
                out.append(f'msgid_plural "{po_escape(plural_of[i])}"')
                for n, form in enumerate(forms):
                    out.append(f'msgstr[{n}] "{po_escape(form)}"')
                out.append("")
                continue
            if sorted(PLACEHOLDER.findall(i)) != sorted(PLACEHOLDER.findall(tr[i])):
                print(f"  [{lang}] placeholder mismatch: {i!r} -> {tr[i]!r}")
                errors += 1
            out.append(f'msgid "{po_escape(i)}"')
            out.append(f'msgstr "{po_escape(tr[i])}"')
            out.append("")
        unused = [k for k in tr if k not in ids]
        with open(os.path.join(ROOT, "po", f"{lang}.po"), "w", encoding="utf-8") as f:
            f.write("\n".join(out))
        print(f"{lang}: {len(ids) - len(missing)}/{len(ids)} translated")
        for m in missing:
            print(f"  [{lang}] missing: {m!r}")
        for u in unused:
            print(f"  [{lang}] unused: {u!r}")

    with open(os.path.join(ROOT, "po", "LINGUAS"), "w") as f:
        f.write("\n".join(langs) + "\n")
    if errors:
        raise SystemExit(f"{errors} placeholder errors")


if __name__ == "__main__":
    main()
