#!/usr/bin/env python3
"""Convert a list of user-guide Markdown chapters into one styled HTML
document, ready to be printed to PDF by a headless browser. See
render-docs (the shell wrapper) for the actual PDF step.
"""
import argparse
import html
import re
import sys
from pathlib import Path
from urllib.parse import urlparse

import mistune

_md = mistune.create_markdown(plugins=["table", "strikethrough"])

LOGO = Path(__file__).resolve().parent / "tag-cof.png"
HERO = Path(__file__).resolve().parent / "screenshots" / "15-home-overview.png"

CSS = """
@page { size: Letter; margin: 2cm 1.8cm; }
:root { color-scheme: light; }
body {
  font-family: "Ubuntu", "Ubuntu Sans", "DejaVu Sans", "Noto Sans", Arial, sans-serif;
  color: #1a1a1a;
  line-height: 1.5;
  font-size: 11pt;
}
h1, h2, h3, h4 { font-family: "Ubuntu", "Ubuntu Sans", sans-serif; line-height: 1.25; }
h1 { font-size: 22pt; border-bottom: 2px solid #772953; padding-bottom: 6px; }
h2 { font-size: 15pt; margin-top: 1.6em; color: #772953; }
h3 { font-size: 12.5pt; margin-top: 1.4em; }
a { color: #772953; text-decoration: none; }
a[href^="#"] { text-decoration: underline; }
code, pre { font-family: "Ubuntu Mono", "DejaVu Sans Mono", monospace; }
code {
  background: #f2f2f2; padding: 0.1em 0.35em; border-radius: 3px;
  font-size: 0.92em;
}
pre code { background: none; padding: 0; }
pre {
  background: #f2f2f2; padding: 0.8em 1em; border-radius: 5px;
  overflow-wrap: break-word; white-space: pre-wrap;
}
blockquote {
  border-left: 4px solid #772953; margin: 1em 0; padding: 0.2em 1em;
  color: #333; background: #faf5f7;
}
img {
  max-width: 100%; display: block; margin: 0.8em 0;
  border: 1px solid #ddd; border-radius: 4px;
}
table { border-collapse: collapse; width: 100%; margin: 1em 0; font-size: 0.95em; }
th, td { border: 1px solid #ccc; padding: 0.4em 0.6em; text-align: left; }
th { background: #f2f2f2; }
hr { border: none; border-top: 1px solid #ccc; margin: 2em 0; }
.chapter { page-break-before: always; }
.chapter.first { page-break-before: avoid; }
.titlepage {
  page-break-after: always;
  display: flex; flex-direction: column;
}
.titlepage .hero {
  width: 100%; margin: 0 0 2em; display: block;
}
.titlepage .title-line {
  display: flex; align-items: baseline; gap: 0.3em; margin-bottom: 1em;
}
.titlepage .title-line img.logo {
  height: 40pt; width: auto; margin: 0; border: none; border-radius: 0;
  display: block; transform: translateY(5%);
}
.titlepage h1 { border: none; font-size: 30pt; margin: 0; }
.titlepage .disclaimer {
  border-left: 4px solid #e95420; background: #fdf1ec; color: #333;
  padding: 0.5em 1em; margin: 0 0 2em; font-size: 10.5pt; max-width: 32em;
}
.toc { list-style: none; padding: 0; }
.toc li { margin: 0.5em 0; font-size: 11.5pt; }
.toc a { color: #1a1a1a; }
"""


def load_markdown_files(paths):
    chapters = []
    for p in paths:
        p = Path(p).resolve()
        if not p.is_file():
            sys.exit(f"error: not a file: {p}")
        chapters.append(p)
    return chapters


def slugify(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")


def rewrite_urls(fragment: str, source_dir: Path, anchor_by_basename: dict) -> str:
    def fix(match, attr):
        prefix, url, suffix = match.group(1), match.group(2), match.group(3)
        parsed = urlparse(url)
        if parsed.scheme or url.startswith("#"):
            return match.group(0)
        if attr == "href":
            base, _, frag = url.partition("#")
            anchor = anchor_by_basename.get(base)
            if anchor:
                new_url = f"#{anchor}" + (f"-{frag}" if frag else "")
                return f"{prefix}{new_url}{suffix}"
            return match.group(0)
        # attr == "src": resolve relative to the chapter's own directory
        target = (source_dir / url).resolve()
        if not target.exists():
            print(f"warning: image not found: {target}", file=sys.stderr)
            return match.group(0)
        return f"{prefix}{target.as_uri()}{suffix}"

    fragment = re.sub(
        r'(<img\b[^>]*\bsrc=")([^"]+)(")',
        lambda m: fix(m, "src"),
        fragment,
    )
    fragment = re.sub(
        r'(<a\b[^>]*\bhref=")([^"]+)(")',
        lambda m: fix(m, "href"),
        fragment,
    )
    return fragment


def build_html(md_paths, title: str) -> str:
    anchor_by_basename = {p.name: f"chapter-{slugify(p.stem)}" for p in md_paths}

    sections = []
    toc_entries = []
    for i, p in enumerate(md_paths):
        text = p.read_text(encoding="utf-8")
        body = _md(text)
        body = rewrite_urls(body, p.parent, anchor_by_basename)

        m = re.search(r"<h1[^>]*>(.*?)</h1>", body, re.S)
        chapter_title = (
            html.unescape(re.sub(r"<[^>]+>", "", m.group(1))).strip() if m else p.stem
        )
        anchor = anchor_by_basename[p.name]
        toc_entries.append((anchor, chapter_title))

        cls = "chapter first" if i == 0 else "chapter"
        sections.append(f'<section class="{cls}" id="{anchor}">\n{body}\n</section>')

    toc_html = "\n".join(
        f'<li><a href="#{anchor}">{html.escape(t)}</a></li>'
        for anchor, t in toc_entries
    )
    logo_img = (
        f'<img class="logo" src="{LOGO.as_uri()}" alt="">' if LOGO.is_file() else ""
    )
    hero_img = (
        f'<img class="hero" src="{HERO.as_uri()}" alt="">' if HERO.is_file() else ""
    )
    titlepage = f"""
<section class="titlepage">
  {hero_img}
  <div class="title-line">{logo_img}<h1>{html.escape(title)}</h1></div>
  <p class="disclaimer"><strong>Prototype documentation.</strong> Ubuntu
  Gamepad is a work in progress prototype — screens, features, and instructions in
  this guide may change.</p>
  <ul class="toc">{toc_html}</ul>
</section>
"""

    return f"""<!doctype html>
<html><head><meta charset="utf-8"><title>{html.escape(title)}</title>
<style>{CSS}</style></head>
<body>
{titlepage}
{"".join(sections)}
</body></html>"""


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("md_files", nargs="+", help="Markdown chapter files, in order")
    ap.add_argument("--title", default="Ubuntu Gamepad — User Guide")
    ap.add_argument(
        "--html-out", required=True, help="Path to write the intermediate HTML"
    )
    args = ap.parse_args()

    paths = load_markdown_files(args.md_files)
    html_doc = build_html(paths, args.title)
    Path(args.html_out).write_text(html_doc, encoding="utf-8")


if __name__ == "__main__":
    main()
