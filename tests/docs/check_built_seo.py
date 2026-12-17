"""Mechanical SEO gate for a built MkDocs documentation site."""

import re
import sys
import xml.etree.ElementTree as ET
from html.parser import HTMLParser
from pathlib import Path

LEAKED_SEGMENT = re.compile(r"^(?:claude|agents|readme|draft|todo)$", re.IGNORECASE)
TITLE_BOUNDS = (10, 140)
DESC_BOUNDS = (30, 300)


class PageParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.in_head = False
        self.in_title = False
        self.in_h1 = False
        self.titles = []
        self.cur_title = ""
        self.description = ""
        self.canonicals = []
        self.robots_values = []
        self.h1s = []
        self.cur_h1 = ""

    def handle_starttag(self, tag, attrs):
        values = dict(attrs)
        if tag == "head":
            self.in_head = True
        elif tag == "title" and self.in_head:
            self.in_title = True
            self.cur_title = ""
        elif tag == "meta" and self.in_head:
            name = (values.get("name") or "").lower()
            if name == "description":
                self.description = (values.get("content") or "").strip()
            elif name == "robots":
                self.robots_values.append((values.get("content") or "").lower())
        elif tag == "link" and self.in_head:
            rel = (values.get("rel") or "").lower().split()
            if "canonical" in rel and values.get("href"):
                self.canonicals.append(values["href"])
        elif tag == "h1":
            self.in_h1 = True
            self.cur_h1 = ""

    def handle_endtag(self, tag):
        if tag == "head":
            self.in_head = False
        elif tag == "title" and self.in_title:
            self.in_title = False
            text = " ".join(self.cur_title.split())
            if text:
                self.titles.append(text)
        elif tag == "h1" and self.in_h1:
            self.in_h1 = False
            text = " ".join(self.cur_h1.split())
            if text:
                self.h1s.append(text)

    def handle_data(self, data):
        if self.in_title:
            self.cur_title += data
        if self.in_h1:
            self.cur_h1 += data


def _sitemap_urls(site_dir: Path) -> set[str]:
    sitemap = site_dir / "sitemap.xml"
    if not sitemap.is_file():
        raise AssertionError(f"missing {sitemap}")
    root = ET.fromstring(sitemap.read_text(encoding="utf-8"))
    ns = {"s": "http://www.sitemaps.org/schemas/sitemap/0.9"}
    urls: set[str] = set()
    for el in root.findall(".//s:loc", ns):
        if not el.text:
            continue
        url = el.text.strip()
        if url in urls:
            raise AssertionError(f"sitemap.xml contains duplicate URL '{url}'")
        urls.add(url)
    return urls


def check_site(site_dir: Path) -> int:
    sitemap_urls = _sitemap_urls(site_dir)
    pages = sorted(p for p in site_dir.rglob("index.html"))
    if not pages:
        raise AssertionError(f"no built HTML pages found under {site_dir}")

    seen_titles: dict[str, str] = {}
    seen_descs: dict[str, str] = {}
    seen_canonicals: dict[str, str] = {}

    for page in pages:
        rel = page.relative_to(site_dir).as_posix()
        segments = [seg for seg in rel.removesuffix("index.html").split("/") if seg]
        for seg in segments:
            if LEAKED_SEGMENT.match(seg):
                raise AssertionError(f"{rel}: leaked internal route segment '{seg}'")

        parsed = PageParser()
        parsed.feed(page.read_text(encoding="utf-8"))

        if len(parsed.titles) != 1:
            raise AssertionError(f"{rel}: expected 1 <title>, found {len(parsed.titles)}")
        title = parsed.titles[0]
        if not (TITLE_BOUNDS[0] <= len(title) <= TITLE_BOUNDS[1]):
            raise AssertionError(f"{rel}: title length {len(title)} outside {TITLE_BOUNDS}")
        if title in seen_titles:
            raise AssertionError(f"{rel}: duplicate title '{title}' (also on {seen_titles[title]})")
        seen_titles[title] = rel

        desc = parsed.description
        if not (DESC_BOUNDS[0] <= len(desc) <= DESC_BOUNDS[1]):
            raise AssertionError(f"{rel}: description length {len(desc)} outside {DESC_BOUNDS}")
        if desc in seen_descs:
            raise AssertionError(f"{rel}: duplicate description (also on {seen_descs[desc]})")
        seen_descs[desc] = rel

        if any("noindex" in value for value in parsed.robots_values):
            raise AssertionError(f"{rel}: built docs page must not carry noindex")
        if len(parsed.canonicals) != 1:
            raise AssertionError(f"{rel}: expected 1 canonical URL, found {len(parsed.canonicals)}")
        canonical = parsed.canonicals[0]
        if canonical in seen_canonicals:
            raise AssertionError(
                f"{rel}: duplicate canonical '{canonical}' (also on {seen_canonicals[canonical]})"
            )
        seen_canonicals[canonical] = rel
        if len(parsed.h1s) != 1:
            raise AssertionError(f"{rel}: expected 1 non-empty <h1>, found {len(parsed.h1s)}")

        if canonical not in sitemap_urls:
            raise AssertionError(f"{rel}: canonical {canonical} missing from sitemap.xml")

    extra = sorted(sitemap_urls - set(seen_canonicals))
    if extra:
        raise AssertionError(f"sitemap.xml contains URLs without matching built pages: {extra}")
    return len(pages)


def main(argv: list[str]) -> int:
    target = Path(argv[1]) if len(argv) > 1 else Path("site")
    count = check_site(target)
    print(f"Docs SEO gate: {count} built pages verified (unique titles, descriptions, canonicals, h1s, sitemap)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
