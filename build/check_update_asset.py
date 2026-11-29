#!/usr/bin/env python3
"""Verify both release mirrors against update.json before announcing a release.

Checks ONLY the two agreed verdicts:
  1. file names: URL tail == RuPix_<version>.zip, top directory ==
     RuPix_<version>/, the four top-level files are all present, and nothing
     outside the allowed subtrees appears（`decoders/` 的随包 DLL 与各自
     许可目录、`docs/` 的三份随包文档）
  2. version: the version parsed from the URL / ZIP top directory matches
     update.json's version.
No sha256, no size, no byte comparison (user decision 2026-11-07).

Usage (from main/):
    python build/check_update_asset.py
    python build/check_update_asset.py --local ../.temp/release-out/RuPix_0.2.0.zip
"""
import argparse
import io
import json
import sys
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MANIFEST = ROOT / "update.json"
# ★ 0.4.1 起包形是**单一完整包**（exe + 许可 + 说明 + 4 枚随包解码器 + docs 三件），
#   不再是 0.4.0 那个四文件信封。所以判据从"条目 ⊆ 四件"改成"四件必须在 + 只许多出
#   `decoders/` 与 `docs/` 这两棵子树"。多带别的东西照旧判失败（"不许夹带"的口径没变）。
# ★ 形状的**唯一真源是 release_pack.py**：它打包时按 `SHELL_FILES / PORTABLE_DOCS /
#   BASELINE` 摆目录，这里直接取同一组常量。写过一份字面量就会像 K219 那样——改包形
#   时忘了改判据，上传后的核对步骤从此恒假失败。
sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_pack import PORTABLE_DOCS, SHELL_FILES  # noqa: E402  （同目录工具，非包）

REQUIRED = set(SHELL_FILES)
ALLOWED_SUBTREES = ("decoders/", "docs/")
ALLOWED_FILES = {f"docs/{name}" for name in PORTABLE_DOCS}
MAX_BYTES = 64 * 1024 * 1024  # memory guard, NOT a size verdict
UA = "RuPix release check"


def fail(msg: str) -> None:
    print(f"[x] {msg}", file=sys.stderr)
    sys.exit(1)


def check_bytes(name: str, data: bytes, version: str) -> bool:
    if len(data) < 4 or data[:2] != b"PK":
        print(f"[x] {name}: not a ZIP")
        return False
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            names = z.namelist()
    except zipfile.BadZipFile as e:
        print(f"[x] {name}: bad ZIP ({e})")
        return False
    top = f"RuPix_{version}/"
    seen = set()
    for raw in names:
        n = raw.replace("\\", "/")
        is_dir = n.endswith("/")
        segs = [p for p in n.split("/") if p]
        if n.startswith("/") or any(p in (".", "..") for p in segs):
            if is_dir:
                continue
            print(f"[x] {name}: illegal path {n}")
            return False
        if not n.startswith(top):
            print(f"[x] {name}: entry outside {top}: {n}")
            return False
        rel = n[len(top):]
        rel_segs = [p for p in rel.split("/") if p]
        if is_dir:
            if not rel_segs:
                continue  # 顶层目录本身
            if rel_segs in (["decoders"], ["docs"]):
                continue
            if rel_segs and rel_segs[0] == "decoders":
                continue  # decoders/<id>_<ver>/ 及其 licenses/ 子树
            print(f"[x] {name}: unexpected directory {rel}")
            return False
        if rel in seen:
            print(f"[x] {name}: duplicate file {rel}")
            return False
        if not (
            rel in REQUIRED
            or rel in ALLOWED_FILES
            or rel.startswith(ALLOWED_SUBTREES[0])
        ):
            print(f"[x] {name}: stray file outside the allowed subtrees: {rel}")
            return False
        seen.add(rel)
    missing = REQUIRED - seen
    if missing:
        print(f"[x] {name}: required file missing: {', '.join(sorted(missing))}")
        return False
    extra = len(seen - REQUIRED)
    print(
        f"[ok] {name}: file names + version {version} match "
        f"({len(REQUIRED)} shell files + {extra} bundled files)"
    )
    return True


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--manifest", default=str(DEFAULT_MANIFEST))
    ap.add_argument("--local", help="check a local ZIP instead of downloading both mirrors")
    args = ap.parse_args()

    m = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    version = str(m.get("version", ""))
    if not version:
        fail("update.json has no version")
    expected = f"RuPix_{version}.zip"
    urls = m.get("urls", {})

    if args.local:
        p = Path(args.local)
        if not p.is_file():
            fail(f"local ZIP missing: {p}")
        if p.name != expected:
            fail(f"file name mismatch: {p.name} != {expected}")
        sys.exit(0 if check_bytes("local", p.read_bytes(), version) else 1)

    ok = True
    for host in ("gitee", "github"):
        url = urls.get(host, "")
        if not url or not url.endswith("/" + expected):
            print(f"[x] {host}: URL file name mismatch (want {expected})")
            ok = False
            continue
        try:
            req = urllib.request.Request(url, headers={"User-Agent": UA})
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = resp.read(MAX_BYTES + 1)
            if len(data) > MAX_BYTES:
                print(f"[x] {host}: response exceeds the memory guard")
                ok = False
                continue
            ok = check_bytes(host, data, version) and ok
        except Exception as e:  # network / decode failure -> report, never crash
            print(f"[x] {host}: download failed: {e}")
            ok = False
    if not ok:
        fail("mirrors not ready: do not announce the release / do not push update.json")
    print(f"[ok] both mirrors agree with update.json ({version})")


if __name__ == "__main__":
    main()
