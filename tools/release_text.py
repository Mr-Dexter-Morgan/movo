"""Text of a GitHub release: the version's items from changelog/<version>.md above the download notes (.github/release-notes.md).

    python tools/release_text.py [--version 1.2.6] [--out dist/github-release.md]

The version defaults to the one in crates/app/Cargo.toml. Fails when changelog/ or changelog/uk/ has no file for it.
The release workflow runs it before the build; `gh release edit v<version> --notes-file <out>` sets it on a release
that is already out.
"""
import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import changelog_files  # noqa: E402
from make_portable import ROOT, version  # noqa: E402

REPO = "https://github.com/web-revizor/movo"


def text(ver: str) -> str:
    changes = changelog_files.section("en", ver)
    changelog_files.section("uk", ver)
    download = (ROOT / ".github" / "release-notes.md").read_text(encoding="utf-8").strip()
    download = download.replace("**Download**", "### Download", 1)
    uk = f"[Що нового українською]({REPO}/blob/main/changelog/uk/{ver}.md)"
    ru = f"[Что нового на русском]({REPO}/blob/main/changelog/ru/{ver}.md)" if (ROOT / "changelog" / "ru" / f"{ver}.md").is_file() else ""
    return "\n\n".join(part for part in (changes, uk, ru, download) if part) + "\n"


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--version", default=None, help="default: crates/app/Cargo.toml")
    p.add_argument("--out", type=Path, default=ROOT / "dist" / "github-release.md")
    a = p.parse_args()
    body = text(a.version or version())
    a.out.parent.mkdir(parents=True, exist_ok=True)
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        f.write(body)
    print(a.out)


if __name__ == "__main__":
    main()
