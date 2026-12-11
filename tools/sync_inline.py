#!/usr/bin/env python3
"""Replace the INLINE_DATA object in docs/index.html with docs/progress.json."""

from __future__ import annotations

import json
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent


def main() -> int:
    data = json.loads((ROOT / "docs/progress.json").read_text())
    inline = json.dumps(data, separators=(",", ":"))
    page = ROOT / "docs/index.html"
    html = page.read_text()
    pattern = re.compile(r"const INLINE_DATA = \{.*?\};", re.S)
    html, count = pattern.subn("const INLINE_DATA = " + inline + ";", html, count=1)
    if count != 1:
        raise SystemExit("INLINE_DATA marker not found")
    page.write_text(html)
    print(f"inline data updated: {len(inline)} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
