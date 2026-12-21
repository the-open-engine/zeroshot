"""Render metadata with the documentation dependencies installed by docs CI."""

import json
import unittest
import xml.etree.ElementTree as ET
from fnmatch import fnmatch
from html.parser import HTMLParser
from pathlib import Path
from types import SimpleNamespace

import yaml
from jinja2 import ChoiceLoader, DictLoader, Environment, FileSystemLoader


class _MkDocsYamlLoader(yaml.SafeLoader):
    pass


_MkDocsYamlLoader.add_constructor(None, lambda _loader, _node: None)


def _load_mkdocs_config(text: str) -> dict:
    return yaml.load(text, Loader=_MkDocsYamlLoader) or {}


def _collect_nav_pages(node) -> set[str]:
    pages: set[str] = set()
    if isinstance(node, str):
        if node.endswith(".md"):
            pages.add(node)
    elif isinstance(node, list):
        for item in node:
            pages.update(_collect_nav_pages(item))
    elif isinstance(node, dict):
        for value in node.values():
            pages.update(_collect_nav_pages(value))
    return pages


class HeadParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.metadata = {}
        self.structured_data = []
        self.in_json = False
        self.in_title = False
        self.title = ""

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "meta":
            self.metadata[attrs.get("property", attrs.get("name"))] = attrs["content"]
        if tag == "script" and attrs.get("type") == "application/ld+json":
            self.in_json = True
        if tag == "title":
            self.in_title = True

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_json = False
        if tag == "title":
            self.in_title = False

    def handle_data(self, data):
        if self.in_json:
            self.structured_data.append(json.loads(data))
        if self.in_title:
            self.title += data


class MetadataTests(unittest.TestCase):
    def setUp(self):
        templates = Path(__file__).resolve().parents[2] / "docs/overrides"
        self.environment = Environment(
            loader=ChoiceLoader(
                [
                    FileSystemLoader(templates),
                    DictLoader(
                        {
                            "base.html": "{% block htmltitle %}{% endblock %}"
                            "{% block extrahead %}{% endblock %}"
                        }
                    ),
                ]
            )
        )

    def test_versioned_social_metadata_and_breadcrumbs_escape_text(self):
        title = 'Run "reviews" & <checks>'
        description = 'A "quoted" description with </script> & details.'
        for version in ("current", "v10.2"):
            for trailing_slash in ("", "/"):
                with self.subTest(version=version, trailing_slash=trailing_slash):
                    root = f"https://zeroshot.sh/docs/{version}"
                    canonical = root + "/guides/review-loop/"
                    rendered = self.environment.get_template("main.html").render(
                        page=SimpleNamespace(
                            title=title,
                            meta={"description": description},
                            canonical_url=canonical,
                            is_homepage=False,
                        ),
                        config=SimpleNamespace(site_url=root + trailing_slash),
                    )
                    parsed = HeadParser()
                    parsed.feed(rendered)
                    self.assertEqual(parsed.title, title + " | zeroshot docs")
                    for key in ("og:title", "twitter:title"):
                        self.assertEqual(
                            parsed.metadata[key], title + " | zeroshot docs"
                        )
                    for key in ("og:description", "twitter:description"):
                        self.assertEqual(parsed.metadata[key], description)
                    self.assertEqual(parsed.metadata["og:url"], canonical)
                    self.assertEqual(
                        parsed.metadata["twitter:card"], "summary_large_image"
                    )
                    self.assertEqual(len(parsed.structured_data), 1)
                    breadcrumbs = parsed.structured_data[0]
                    self.assertEqual(breadcrumbs["@type"], "BreadcrumbList")
                    items = breadcrumbs["itemListElement"]
                    self.assertEqual(items[0]["item"], root + "/")
                    self.assertEqual(items[1]["item"], canonical)
                    self.assertEqual(items[1]["name"], title)

    def test_homepage_and_authored_titles_match_search_and_social_previews(self):
        for label, homepage, file_ref, metadata, expected in (
            (
                "direct-homepage",
                True,
                None,
                {},
                "zeroshot documentation | Coding agents and QA workflows",
            ),
            (
                "tabbed-homepage",
                False,
                SimpleNamespace(src_uri="index.md"),
                {},
                "zeroshot documentation | Coding agents and QA workflows",
            ),
            (
                "authored-title",
                False,
                SimpleNamespace(src_uri="reference/python.md"),
                {"title": "Python API"},
                "Python API | zeroshot docs",
            ),
        ):
            with self.subTest(case=label):
                page = SimpleNamespace(
                    title="Overview",
                    meta=metadata,
                    canonical_url="https://zeroshot.sh/docs/current/",
                    is_homepage=homepage,
                )
                if file_ref is not None:
                    page.file = file_ref
                parsed = HeadParser()
                parsed.feed(
                    self.environment.get_template("main.html").render(
                        page=page,
                        config=SimpleNamespace(
                            site_url="https://zeroshot.sh/docs/current/",
                            site_description="Documentation for coding agents.",
                        ),
                    )
                )
                self.assertEqual(parsed.title, expected)
                self.assertEqual(parsed.metadata["og:title"], expected)
                self.assertEqual(parsed.metadata["twitter:title"], expected)
                if label != "authored-title":
                    self.assertEqual(parsed.structured_data, [])

    def test_missing_page_has_a_documentation_title(self):
        parsed = HeadParser()
        parsed.feed(self.environment.get_template("main.html").render(page=None))
        self.assertEqual(parsed.title, "zeroshot docs")

    def test_sitemap_uses_verified_content_dates_and_omits_unknown_dates(self):
        pages = [
            SimpleNamespace(
                page=SimpleNamespace(
                    is_link=False,
                    canonical_url=f"https://zeroshot.sh/docs/current/{route}/",
                    abs_url=None,
                    update_date="2026-11-08",
                    meta={"sitemap_lastmod": changed},
                )
            )
            for route, changed in (("known", "2026-10-04"), ("unknown", None))
        ]
        rendered = self.environment.get_template("sitemap.xml").render(pages=pages)
        root = ET.fromstring(rendered)
        namespace = {"s": "http://www.sitemaps.org/schemas/sitemap/0.9"}
        urls = root.findall("s:url", namespace)
        self.assertEqual(len(urls), 2)
        self.assertEqual(
            urls[0].findtext("s:lastmod", namespaces=namespace), "2026-10-04"
        )
        self.assertIsNone(urls[1].find("s:lastmod", namespace))

    def test_nav_parser_ignores_comments_and_unquotes_paths(self):
        parsed = _load_mkdocs_config(
            "nav:\n"
            "  - Docs:\n"
            "      # - Commented: hidden/commented.md\n"
            "      - Quoted: 'guides/quoted.md'\n"
            "      - Plain: index.md\n"
            "  - External: https://app.zeroshot.sh/docs\n"
            "markdown_extensions:\n"
            "  - pymdownx.superfences:\n"
            "      custom_fences:\n"
            "        - format: !!python/name:pymdownx.superfences.fence_code_format\n"
        )
        self.assertEqual(
            _collect_nav_pages(parsed.get("nav")),
            {"guides/quoted.md", "index.md"},
        )

    def test_every_docs_markdown_file_is_either_in_nav_or_excluded(self):
        repo = Path(__file__).resolve().parents[2]
        config = _load_mkdocs_config((repo / "mkdocs.yml").read_text(encoding="utf-8"))
        nav_pages = _collect_nav_pages(config.get("nav"))
        exclude_raw = config.get("exclude_docs")
        self.assertIsInstance(exclude_raw, str, "mkdocs.yml must declare exclude_docs")
        excludes = [line.strip() for line in exclude_raw.splitlines() if line.strip()]

        def is_excluded(rel: str) -> bool:
            name = Path(rel).name
            return any(
                rel == pattern
                or name == pattern
                or (pattern.endswith("/") and rel.startswith(pattern))
                or fnmatch(rel, pattern)
                or fnmatch(name, pattern)
                for pattern in excludes
            )

        internal_in_nav = sorted(
            page for page in nav_pages if Path(page).name in {"AGENTS.md", "CLAUDE.md", "README.md"}
        )
        self.assertEqual(internal_in_nav, [], f"Internal files must not appear in nav: {internal_in_nav}")

        docs_dir = repo / "docs"
        stray = sorted(
            path.relative_to(docs_dir).as_posix()
            for path in docs_dir.rglob("*.md")
            if path.relative_to(docs_dir).as_posix() not in nav_pages
            and not is_excluded(path.relative_to(docs_dir).as_posix())
        )
        self.assertEqual(
            stray,
            [],
            f"Markdown files in docs/ must be listed in mkdocs.yml nav or exclude_docs: {stray}",
        )


if __name__ == "__main__":
    unittest.main()
