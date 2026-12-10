#!/usr/bin/env python3

import importlib.util
import sys
from pathlib import Path
from types import ModuleType
from xml.etree import ElementTree

ROOT = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1]
APP_ID = "eu.vanadrighem.conduit"

CHANGELOG = """# Changelog

## [0.2.0](https://example.test/compare/v0.1.0...v0.2.0) (2026-02-03)


### Features

* **composer:** add `Also send` & more ([#7](https://example.test/issues/7)) ([abc1234](https://example.test/commit/abc1234))
* plain feature ([def5678](https://example.test/commit/def5678))


### Bug Fixes

* **timeline:** keep <b> literal ([0123abc](https://example.test/commit/0123abc))

## 0.1.0 (2026-01-02)

Prose only, no list.
"""

METAINFO = """<component>
  <releases>
    <release version="0.2.0" date="2026-02-03"> <!-- x-release-please-version-date -->
      <url type="details">https://example.test/v0.2.0</url> <!-- x-release-please-version -->
    </release>
  </releases>

</component>
"""


def load_generator() -> ModuleType:
    path = ROOT / "data" / "metainfo_releases.py"
    spec = importlib.util.spec_from_file_location("metainfo_releases", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


GENERATOR = load_generator()


def expect_value_error(metainfo: str, changelog: str, message: str) -> None:
    try:
        GENERATOR.fill_release_history(metainfo, changelog)
    except ValueError as error:
        assert message in str(error), error
    else:
        raise AssertionError(f"expected a ValueError mentioning {message!r}")


def test_changelog_versions_dates_and_bullets_are_parsed() -> None:
    releases = GENERATOR.parse_changelog(CHANGELOG)

    assert [(release.version, release.date) for release in releases] == [
        ("0.2.0", "2026-02-03"),
        ("0.1.0", "2026-01-02"),
    ]
    assert releases[0].sections == {
        "Features": ["composer: add Also send & more (#7)", "plain feature"],
        "Bug Fixes": ["timeline: keep <b> literal"],
    }
    assert releases[1].sections == {}


def test_history_lists_every_version_as_valid_escaped_xml() -> None:
    filled = GENERATOR.fill_release_history(METAINFO, CHANGELOG)
    releases = ElementTree.fromstring(filled).findall("./releases/release")

    assert [release.attrib for release in releases] == [
        {"version": "0.2.0", "date": "2026-02-03"},
        {"version": "0.1.0", "date": "2026-01-02"},
    ]
    assert [release.findtext("url") for release in releases] == [
        "https://github.com/adrighem/Conduit/releases/tag/v0.2.0",
        "https://github.com/adrighem/Conduit/releases/tag/v0.1.0",
    ]
    newest = releases[0].find("description")
    assert newest is not None and newest.attrib == {"translate": "no"}
    assert [item.text for item in newest.iter("li")] == [
        "composer: add Also send & more (#7)",
        "plain feature",
        "timeline: keep <b> literal",
    ]
    assert [paragraph.text for paragraph in newest.iter("p")] == ["Features", "Bug Fixes"]
    assert releases[1].findtext("description/p") == GENERATOR.FALLBACK_NOTES
    assert "x-release-please" not in filled
    assert filled.endswith("  </releases>\n\n</component>\n")


def test_mismatched_or_malformed_inputs_fail_loudly() -> None:
    expect_value_error(
        METAINFO.replace('version="0.2.0"', 'version="0.3.0"'),
        CHANGELOG,
        "does not match",
    )
    expect_value_error(METAINFO, "# Changelog\n", "no released version")
    expect_value_error(METAINFO, "## Unreleased\n", "unrecognized changelog version")
    expect_value_error("<component/>", CHANGELOG, "no <release> entry")
    expect_value_error(
        '<component><release version="0.2.0"/></component>',
        CHANGELOG,
        "expected one <releases> block",
    )


def test_repository_changelog_fills_the_repository_metainfo() -> None:
    changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    metainfo = (ROOT / "data" / f"{APP_ID}.metainfo.xml.in").read_text(encoding="utf-8")

    filled = GENERATOR.fill_release_history(metainfo, changelog)
    versions = [
        release.attrib["version"]
        for release in ElementTree.fromstring(filled).findall("./releases/release")
    ]

    assert versions == [
        release.version for release in GENERATOR.parse_changelog(changelog)
    ]
    assert len(versions) == len(set(versions)) > 1
    assert versions[-1] == "0.1.0"


def main() -> None:
    tests = [
        test_changelog_versions_dates_and_bullets_are_parsed,
        test_history_lists_every_version_as_valid_escaped_xml,
        test_mismatched_or_malformed_inputs_fail_loudly,
        test_repository_changelog_fills_the_repository_metainfo,
    ]
    for test in tests:
        test()
    print(f"metainfo release history checks passed ({len(tests)} tests)")


if __name__ == "__main__":
    main()
