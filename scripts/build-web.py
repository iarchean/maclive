#!/usr/bin/env python3
"""
MacLive Web & Open Plugin Registry Compiler
- Validates all plugins under `plugins/<slug>/manifest.json`
- Computes SHA-256 integrity hashes (`entrySha256`) for every plugin script
- Syncs `plugins/registry.json` (offline fallback bundled into MacLive.app)
- Builds static deployable bundle into `web/dist/` for https://maclive.archeanz.com
"""

from __future__ import annotations

import datetime
import hashlib
import json
import os
import shutil
import sys
from pathlib import Path

BASE_URL = os.environ.get("MACLIVE_BASE_URL", "https://maclive.archeanz.com").rstrip("/")
ROOT = Path(__file__).resolve().parent.parent
PLUGINS_DIR = ROOT / "plugins"
WEB_PUBLIC = ROOT / "web" / "public"
WEB_DIST = ROOT / "web" / "dist"

# Canonical display ordering for official plugins; community plugins sort alphabetically after.
OFFICIAL_ORDER = ["bilibili", "douyin", "youtube", "twitch", "douyu", "huya"]


def validate_manifest(slug: str, manifest: dict) -> list[str]:
    errors: list[str] = []
    for req in ("id", "name", "version", "entry"):
        if not isinstance(manifest.get(req), str) or not manifest[req].strip():
            errors.append(f"[{slug}] missing required string field `{req}`")
    if manifest.get("apiVersion") != 1:
        errors.append(f"[{slug}] apiVersion must be 1 (got {manifest.get('apiVersion')!r})")
    perms = manifest.get("permissions")
    if not isinstance(perms, dict) or not isinstance(perms.get("network"), list):
        errors.append(f"[{slug}] permissions.network must be a list of host patterns")
    return errors


def build() -> None:
    if WEB_DIST.exists():
        shutil.rmtree(WEB_DIST)
    WEB_DIST.mkdir(parents=True, exist_ok=True)
    (WEB_DIST / "plugins").mkdir(parents=True, exist_ok=True)
    (WEB_DIST / "sdk").mkdir(parents=True, exist_ok=True)

    # Copy static web assets (index.html, styles.css, app.js, favicon.svg, etc.)
    if WEB_PUBLIC.is_dir():
        for item in WEB_PUBLIC.iterdir():
            dest = WEB_DIST / item.name
            if item.is_dir():
                shutil.copytree(item, dest, dirs_exist_ok=True)
            else:
                shutil.copy2(item, dest)

    # Copy TypeScript SDK definitions for plugin developers
    sdk_dts = PLUGINS_DIR / "sdk" / "index.d.ts"
    if sdk_dts.is_file():
        shutil.copy2(sdk_dts, WEB_DIST / "sdk" / "index.d.ts")

    # Discover all plugin directories containing manifest.json
    plugin_dirs: list[Path] = []
    for child in sorted(PLUGINS_DIR.iterdir()):
        if child.is_dir() and (child / "manifest.json").is_file():
            plugin_dirs.append(child)

    def sort_key(p: Path) -> tuple[int, str]:
        try:
            return (OFFICIAL_ORDER.index(p.name), p.name)
        except ValueError:
            return (len(OFFICIAL_ORDER), p.name)

    plugin_dirs.sort(key=sort_key)

    entries: list[dict] = []
    all_errors: list[str] = []

    for pdir in plugin_dirs:
        slug = pdir.name
        manifest_path = pdir / "manifest.json"
        try:
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        except Exception as exc:
            all_errors.append(f"[{slug}] invalid JSON in manifest.json: {exc}")
            continue

        errs = validate_manifest(slug, manifest)
        if errs:
            all_errors.extend(errs)
            continue

        entry_name = manifest["entry"]
        entry_path = pdir / entry_name
        if not entry_path.is_file():
            all_errors.append(f"[{slug}] entry file `{entry_name}` not found")
            continue

        script_bytes = entry_path.read_bytes()
        entry_sha256 = hashlib.sha256(script_bytes).hexdigest()

        # Copy plugin files to web/dist/plugins/<slug>/
        out_dir = WEB_DIST / "plugins" / slug
        out_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(manifest_path, out_dir / "manifest.json")
        shutil.copy2(entry_path, out_dir / entry_name)

        entry_obj = {
            "id": manifest["id"],
            "slug": slug,
            "name": manifest["name"],
            "author": manifest.get("author", "Community"),
            "version": manifest["version"],
            "apiVersion": manifest["apiVersion"],
            "description": manifest.get("description", ""),
            "domains": manifest.get("domains", []),
            "urlPatterns": manifest.get("urlPatterns", []),
            "capabilities": manifest.get("capabilities", []),
            "permissions": manifest.get("permissions", {}),
            "settingsSchema": manifest.get("settingsSchema", []),
            "manifestUrl": f"{BASE_URL}/plugins/{slug}/manifest.json",
            "entryUrl": f"{BASE_URL}/plugins/{slug}/{entry_name}",
            "entrySha256": entry_sha256,
            "sizeBytes": len(script_bytes),
        }
        if isinstance(manifest.get("badge"), dict):
            entry_obj["badge"] = manifest["badge"]
        entries.append(entry_obj)

    if all_errors:
        print("Plugin registry validation failed:", file=sys.stderr)
        for err in all_errors:
            print(f"  - {err}", file=sys.stderr)
        sys.exit(1)

    today = datetime.date.today().isoformat()
    registry = {
        "name": "MacLive Official Plugin Registry",
        "baseUrl": BASE_URL,
        "updatedAt": today,
        "plugins": entries,
    }

    registry_json = json.dumps(registry, ensure_ascii=False, indent=2) + "\n"
    (WEB_DIST / "registry.json").write_text(registry_json, encoding="utf-8")
    (PLUGINS_DIR / "registry.json").write_text(registry_json, encoding="utf-8")

    print(
        f"Built MacLive web & registry ({len(entries)} plugins) -> {WEB_DIST} "
        f"(base={BASE_URL})"
    )
    for e in entries:
        print(f"  - {e['slug']:10s} {e['id']:28s} v{e['version']} sha256={e['entrySha256'][:12]}...")


if __name__ == "__main__":
    build()
