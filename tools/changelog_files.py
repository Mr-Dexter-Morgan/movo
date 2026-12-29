"""Movo's changelog as the release tools need it: changelog/ (English) and changelog/uk/, a file per version.

A module for make_release.py and release_text.py. The marks ★ / ⚠ of an item and comments are for the changelog tool:
left out here, an installed copy shows the notes as they are.
"""
import re
import sys

from make_portable import ROOT

FOLDERS = {"en": ROOT / "changelog", "uk": ROOT / "changelog" / "uk", "ru": ROOT / "changelog" / "ru"}
GENERATED = {"en": ROOT / "CHANGELOG.md", "uk": ROOT / "CHANGELOG.uk.md"}


def clean(text: str) -> str:
    text = re.sub(r"\n?<!--.*?-->", "", text, flags=re.S)
    return re.sub(r"^- [★⚠]\ufe0f? *", "- ", text, flags=re.M).strip()


def read(lang: str, name: str) -> str:
    return clean((FOLDERS[lang] / f"{name}.md").read_text(encoding="utf-8"))


def items(text: str) -> str:
    """A version's text without its own heading."""
    return re.sub(r"\A## .*\n?", "", text).strip()


def section(lang: str, ver: str) -> str:
    """The items of a released version; stops when it has no file."""
    file = FOLDERS[lang] / f"{ver}.md"
    if not file.is_file() or not items(read(lang, ver)):
        sys.exit(f"{file.relative_to(ROOT).as_posix()} is missing or empty: make it with the changelog tool's `release`")
    return items(read(lang, ver))


def notes(ver: str) -> str:
    """Both languages in one text, each after its marker, every version in it: an installed copy shows the versions
    after its own in its language (crates/changelog reads it). Items not released yet, in a build packed to be tried,
    go under `ver` when that has no file."""
    parts = []
    for lang, folder in FOLDERS.items():
        versions = sorted((f.stem for f in folder.glob("*.md") if re.fullmatch(r"\d+\.\d+\.\d+", f.stem)),
                          key=lambda v: tuple(map(int, v.split("."))), reverse=True)
        if lang == "ru":
            versions = sorted(set(versions) | {f.stem for f in FOLDERS["en"].glob("*.md")
                                              if re.fullmatch(r"\d+\.\d+\.\d+", f.stem)},
                              key=lambda v: tuple(map(int, v.split("."))), reverse=True)
        texts = [read(lang if (folder / f"{v}.md").is_file() else "en", v) for v in versions]
        ahead = items(read(lang, "unreleased"))
        if lang == "ru" and not ahead:
            ahead = items(read("en", "unreleased"))
        if ahead and ver not in versions:
            texts.insert(0, f"## {ver}\n\n{ahead}")
        title = "# Что нового в Movo" if lang == "ru" else GENERATED[lang].read_text(encoding="utf-8").split("\n", 1)[0]
        parts.append(f"<!-- lang: {lang} -->\n" + "\n\n".join([title, *texts]) + "\n")
    return "\n".join(parts)
