#!/bin/sh
set -eu

# Extend this template with any build and smoke checks the project needs.
# The pipeline reads ADA_CLAIM / ADA_UNKNOWN lines as structured acceptance evidence.
# This template requires a detected POSIX shell and Python (python3 or python).
PYTHON=""
if command -v python3 >/dev/null 2>&1; then
  PYTHON=python3
elif command -v python >/dev/null 2>&1; then
  PYTHON=python
else
  echo "ADA: python3 or python is required for the web verification template; report this limitation under unknowns." >&2
  printf 'ADA_UNKNOWN|web-verify-python|Python is required for the web verification template|kind=routes-states|value=python missing\n'
  exit 1
fi
"$PYTHON" - <<'PY'
import json
import os
import re
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

root = Path.cwd()
namespaces = {
    "www.w3.org/",
    "www.w3.org/2000/svg",
    "www.w3.org/1999/xhtml",
    "www.w3.org/1999/xlink",
}
http_urls = re.compile(r"""https?://[^\s"'<>`\\()]+""", re.IGNORECASE)


def claim(passed, claim_id, text, kind, expected=None, actual=None):
    fields = ["ADA_CLAIM", "1" if passed else "0", claim_id, text, f"kind={kind}"]
    if expected is not None:
        fields.append(f"expected={expected}")
    if actual is not None:
        fields.append(f"actual={actual}")
    print(" | ".join(fields))


def unknown(unknown_id, text, kind, value=None):
    fields = ["ADA_UNKNOWN", unknown_id, text, f"kind={kind}"]
    if value is not None:
        fields.append(f"value={value}")
    print(" | ".join(fields))


def skip(skip_id, reason, kind, no_tests_ran=False):
    fields = ["ADA_SKIP", skip_id, reason, f"kind={kind}"]
    if no_tests_ran:
        fields.append("noTestsRan=1")
    else:
        fields.append("noTestsRan=0")
    print(" | ".join(fields))


class CheckFailure(Exception):
    pass


def check_http_urls(source, text):
    for match in http_urls.finditer(text):
        url = match.group()
        if url.split("://", 1)[1] not in namespaces:
            raise CheckFailure(f"{source}: external URL: {url}")


class References(HTMLParser):
    def __init__(self, source):
        super().__init__()
        self.source = source

    def handle_starttag(self, tag, attrs):
        for name, value in attrs:
            if value is None:
                continue
            value = value.strip()
            check_http_urls(self.source, value)
            if name not in {"src", "href", "xlink:href"}:
                continue
            url = urlsplit(value)
            if url.scheme:
                continue
            if url.netloc:
                raise CheckFailure(f"{self.source}: external URL: {value}")
            if url.path:
                path = unquote(url.path)
                base = root if path.startswith("/") else self.source.parent
                target = (base / path.lstrip("/")).resolve()
                if not target.is_relative_to(root) or not target.exists():
                    raise CheckFailure(f"{self.source}: missing {name}: {value}")


def run_claim(claim_id, text, kind, expected, check):
    try:
        check()
    except CheckFailure as error:
        print(str(error), file=sys.stderr)
        claim(False, claim_id, text, kind, expected, str(error))
        return False
    claim(True, claim_id, text, kind, expected)
    return True


sources = []


def required_files():
    missing = [name for name in ("index.html", "styles.css") if not (root / name).is_file()]
    if missing:
        raise CheckFailure(f"missing file: {missing[0]}")


def collect_sources():
    for folder, dirs, files in os.walk("."):
        dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d not in {"node_modules", "dist"})
        for name in sorted(files):
            source = Path(folder) / name
            suffix = source.suffix.lower()
            if suffix in {".html", ".htm", ".svg", ".css", ".js", ".mjs"}:
                content = source.read_text(encoding="utf-8")
                sources.append((source, suffix, content))


def no_external_urls():
    for source, suffix, content in sources:
        check_http_urls(source, content)


def local_references():
    for source, suffix, content in sources:
        if suffix in {".html", ".htm", ".svg"}:
            parser = References(source)
            parser.feed(content)
            parser.close()


def web_accessibility_config():
    config = {
        "enabled": False,
        "controlsNamed": True,
        "imageAlt": True,
        "lang": True,
        "language": None,
    }
    path = root / ".ada" / "acceptance.json"
    if path.is_file():
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            print(f"ADA: ignoring invalid {path}: {error}", file=sys.stderr)
            data = {}
        a11y = data.get("webAccessibility") if isinstance(data, dict) else None
        if isinstance(a11y, dict):
            config["enabled"] = bool(a11y.get("enabled", True))
            for key in ("controlsNamed", "imageAlt", "lang"):
                if key in a11y:
                    config[key] = bool(a11y.get(key))
            language = a11y.get("language")
            if isinstance(language, str) and language.strip():
                config["language"] = language.strip().lower()
    env = os.environ.get("ADA_WEB_A11Y", "").strip().lower()
    if env in {"1", "true", "yes", "on"}:
        config["enabled"] = True
    return config


class Accessibility(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.html_seen = False
        self.lang = None
        self.images = 0
        self.images_missing_alt = []
        self.controls = []
        self.open_controls = []
        self.labels_for = set()
        self.label_depth = 0

    def handle_starttag(self, tag, attrs):
        tag = tag.lower()
        attrs = {name.lower(): (value if value is not None else "") for name, value in attrs}
        if tag == "html":
            self.html_seen = True
            if self.lang is None:
                self.lang = attrs.get("lang", "").strip()
        elif tag == "img":
            self.images += 1
            if "alt" not in attrs:
                self.images_missing_alt.append(attrs.get("src") or "(no src)")
            alt = attrs.get("alt", "").strip()
            if alt:
                for control in self.open_controls:
                    control["text"].append(alt)
        if tag == "label":
            self.label_depth += 1
            target = attrs.get("for", "").strip()
            if target:
                self.labels_for.add(target)
        if tag == "a" and "href" not in attrs:
            return
        if tag == "input" and attrs.get("type", "text").lower() == "hidden":
            return
        if tag in {"button", "select", "textarea", "a", "input"}:
            control = {
                "tag": tag,
                "attrs": attrs,
                "text": [],
                "in_label": self.label_depth > 0,
            }
            if tag == "input":
                self.controls.append(control)
            else:
                self.open_controls.append(control)

    def handle_endtag(self, tag):
        tag = tag.lower()
        if tag == "label" and self.label_depth > 0:
            self.label_depth -= 1
        for index in range(len(self.open_controls) - 1, -1, -1):
            if self.open_controls[index]["tag"] == tag:
                self.controls.append(self.open_controls.pop(index))
                break

    def handle_data(self, data):
        for control in self.open_controls:
            control["text"].append(data)


def control_has_name(control, labels_for):
    attrs = control["attrs"]
    for key in ("aria-label", "aria-labelledby", "title"):
        if attrs.get(key, "").strip():
            return True
    tag = control["tag"]
    if tag == "input":
        kind = attrs.get("type", "text").lower()
        if kind in {"submit", "button", "reset"} and attrs.get("value", "").strip():
            return True
        if kind == "image" and attrs.get("alt", "").strip():
            return True
    if attrs.get("id", "").strip() in labels_for:
        return True
    if control.get("in_label"):
        return True
    if tag in {"button", "a", "select", "textarea"}:
        return bool("".join(control["text"]).strip())
    return False


def accessibility_claims():
    config = web_accessibility_config()
    if not config["enabled"]:
        skip(
            "web-accessibility",
            "optional web accessibility claims are not enabled in .ada/acceptance.json (webAccessibility) or ADA_WEB_A11Y=1",
            "accessibility",
        )
        return True
    html_sources = [(source, content) for source, suffix, content in sources if suffix in {".html", ".htm"}]
    parser = Accessibility()
    for _source, content in html_sources:
        parser.feed(content)
        parser.close()
    passed_all = True
    if not config["imageAlt"]:
        skip("a11y-image-alt", "image alt claim disabled in webAccessibility config", "accessibility")
    else:
        if not html_sources:
            actual = "no HTML documents found"
        elif parser.images_missing_alt:
            actual = "missing alt: " + ", ".join(parser.images_missing_alt[:5])
        else:
            actual = f"{parser.images} image(s) declare alt"
        passed = bool(html_sources) and not parser.images_missing_alt
        claim(
            passed,
            "a11y-image-alt",
            "every image declares an alt attribute",
            "accessibility",
            "all <img> elements have alt",
            actual,
        )
        passed_all = passed_all and passed
    if not config["controlsNamed"]:
        skip("a11y-controls-named", "controls named claim disabled in webAccessibility config", "accessibility")
    else:
        unnamed = []
        for control in parser.controls:
            if not control_has_name(control, parser.labels_for):
                ident = control["attrs"].get("id") or control["attrs"].get("name") or "(no id)"
                unnamed.append(f"<{control['tag']} #{ident}>")
        if not html_sources:
            actual = "no HTML documents found"
        elif unnamed:
            actual = "unnamed controls: " + ", ".join(unnamed[:5])
        else:
            actual = f"{len(parser.controls)} control(s) have accessible names"
        passed = bool(html_sources) and not unnamed
        claim(
            passed,
            "a11y-controls-named",
            "every interactive control has an accessible name",
            "accessibility",
            "every interactive control has an accessible name",
            actual,
        )
        passed_all = passed_all and passed
    if not config["lang"]:
        skip("a11y-lang", "document language claim disabled in webAccessibility config", "language")
    else:
        expected_lang = config["language"]
        declared = (parser.lang or "").strip()
        matches = True
        if expected_lang and declared:
            lowered = declared.lower()
            matches = lowered == expected_lang or lowered.startswith(expected_lang + "-")
        if not html_sources:
            actual = "no HTML documents found"
        elif not parser.html_seen:
            actual = "missing <html> root"
        elif not declared:
            actual = "html lang attribute missing or empty"
        elif not matches:
            actual = f"html lang={declared!r} does not match {expected_lang!r}"
        else:
            actual = f"html lang={declared}"
        expected = (
            f"html lang declares {expected_lang!r}" if expected_lang else "html root declares a non-empty lang attribute"
        )
        passed = bool(html_sources) and parser.html_seen and bool(declared) and matches
        claim(
            passed,
            "a11y-lang",
            "document declares its language",
            "language",
            expected,
            actual,
        )
        passed_all = passed_all and passed
    return passed_all


ok = run_claim(
    "required-files",
    "required web files exist",
    "routes-states",
    "index.html and styles.css present",
    required_files,
)
try:
    collect_sources()
except OSError as error:
    print(str(error), file=sys.stderr)
    claim(False, "source-scan", "project files are readable", "routes-states", "readable files", str(error))
    ok = False
if ok:
    ok = run_claim(
        "no-external-urls",
        "no external URLs in project files",
        "routes-states",
        "no remote URLs",
        no_external_urls,
    ) and ok
    ok = run_claim(
        "local-references",
        "all local references resolve inside the project",
        "routes-states",
        "existing local targets",
        local_references,
    ) and ok
    claim(
        ok,
        "web-static-smoke",
        "local site assets are self-contained and serveable",
        "smoke",
        "all static checks pass",
        "all static checks pass" if ok else "one or more static checks failed",
    )
    unknown(
        "web-interactive-states",
        "Interactive states were not exercised by the static verification template",
        "routes-states",
        "no browser in .ada-verify.sh",
    )
a11y_ok = accessibility_claims() if ok else True
if not ok or not a11y_ok:
    raise SystemExit(1)
print("OK")
PY
