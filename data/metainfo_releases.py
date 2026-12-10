#!/usr/bin/env python3
"""Fill the AppStream release history of the metainfo from CHANGELOG.md.

Release Please only rewrites the version of the single `<release>` entry in
the metainfo template, so the history would be lost on every release. The
changelog it maintains already holds every version, date and change, so the
build replaces the `<releases>` block with one entry per changelog version.
"""

import re
import sys
from dataclasses import dataclass, field
from pathlib import Path
from xml.sax.saxutils import escape

RELEASE_URL = "https://github.com/adrighem/Conduit/releases/tag/v{version}"
FALLBACK_NOTES = "See the linked release notes for the changes in this version."

VERSION_HEADING = re.compile(
    r"^## \[?(?P<version>\d+\.\d+\.\d+)\]?(?:\([^)]*\))? \((?P<date>\d{4}-\d{2}-\d{2})\)$"
)
SECTION_HEADING = re.compile(r"^### (?P<title>.+)$")
BULLET = re.compile(r"^\* (?P<text>.+)$")
COMMIT_LINK = re.compile(r"\s*\(\[[0-9a-f]{7,40}\]\([^)]*\)\)")
MARKDOWN_LINK = re.compile(r"\[([^\]]+)\]\([^)]*\)")
SCOPE = re.compile(r"^\*\*(?P<scope>[^*]+):\*\* ")
RELEASES_BLOCK = re.compile(r"(?<=<releases>\n).*?(?=^\s*</releases>)", re.S | re.M)
TEMPLATE_VERSION = re.compile(r'<release version="(?P<version>[^"]+)"')


@dataclass
class Release:
    version: str
    date: str
    sections: dict[str, list[str]] = field(default_factory=dict)


def plain_text(bullet: str) -> str:
    """A changelog bullet without commit links, link targets or emphasis."""
    text = COMMIT_LINK.sub("", bullet)
    text = MARKDOWN_LINK.sub(r"\1", text)
    text = SCOPE.sub(lambda match: f"{match['scope']}: ", text)
    return text.replace("**", "").replace("`", "").strip()


def parse_changelog(changelog: str) -> list[Release]:
    """Every released version in the changelog, newest first."""
    releases: list[Release] = []
    section: list[str] | None = None
    for line in changelog.splitlines():
        if version := VERSION_HEADING.match(line):
            releases.append(Release(version["version"], version["date"]))
            section = None
        elif line.startswith("## "):
            raise ValueError(f"unrecognized changelog version heading: {line!r}")
        elif not releases:
            continue
        elif heading := SECTION_HEADING.match(line):
            section = releases[-1].sections.setdefault(heading["title"].strip(), [])
        elif section is not None and (bullet := BULLET.match(line)):
            section.append(plain_text(bullet["text"]))
    if not releases:
        raise ValueError("the changelog lists no released version")
    return releases


def render_release(release: Release) -> str:
    lines = [
        f'    <release version="{escape(release.version)}" date="{release.date}">',
        f'      <url type="details">{RELEASE_URL.format(version=release.version)}</url>',
        '      <description translate="no">',
    ]
    sections = {title: items for title, items in release.sections.items() if items}
    if not sections:
        lines.append(f"        <p>{FALLBACK_NOTES}</p>")
    for title, items in sections.items():
        lines.append(f"        <p>{escape(title)}</p>")
        lines.append("        <ul>")
        lines.extend(f"          <li>{escape(item)}</li>" for item in items)
        lines.append("        </ul>")
    lines += ["      </description>", "    </release>"]
    return "\n".join(lines) + "\n"


def fill_release_history(metainfo: str, changelog: str) -> str:
    """The metainfo with one `<release>` entry per changelog version."""
    releases = parse_changelog(changelog)
    template_version = TEMPLATE_VERSION.search(metainfo)
    if template_version is None:
        raise ValueError("the metainfo template has no <release> entry")
    if template_version["version"] != releases[0].version:
        raise ValueError(
            f"metainfo release {template_version['version']} does not match "
            f"the newest changelog version {releases[0].version}"
        )
    history = "".join(render_release(release) for release in releases)
    filled, count = RELEASES_BLOCK.subn(lambda _: history, metainfo)
    if count != 1:
        raise ValueError(f"expected one <releases> block in the metainfo, found {count}")
    return filled


def main(argv: list[str]) -> None:
    if len(argv) != 4:
        raise SystemExit(f"usage: {argv[0]} METAINFO_IN CHANGELOG OUTPUT")
    metainfo, changelog, output = (Path(argument) for argument in argv[1:])
    output.write_text(
        fill_release_history(
            metainfo.read_text(encoding="utf-8"),
            changelog.read_text(encoding="utf-8"),
        ),
        encoding="utf-8",
    )


if __name__ == "__main__":
    main(sys.argv)
