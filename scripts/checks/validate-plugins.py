#!/usr/bin/env python3
"""Validate community plugins under plugins/ and verify or update plugins/index.json."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PLUGINS_DIR = REPO_ROOT / "plugins"
INDEX_PATH = PLUGINS_DIR / "index.json"

SLUG_RE = re.compile(r"^[a-z0-9]+(-[a-z0-9]+)*$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$")
NETWORK_HOST_RE = re.compile(r"^(\*\.)?[A-Za-z0-9._:\[\]-]+$")
REMOTE_SCRIPT_RE = re.compile(
    r"""(<script[^>]+src\s*=\s*["']https?://|import\s*\(\s*["']https?://|from\s+["']https?://)""",
    re.IGNORECASE,
)

RESERVED_IDS = {"sdk", "audio", "core", "simstim", "system", "p"}
VALID_SLOTS = {"session.tab", "session.drawer", "sidebar.view"}
VALID_HOOKS = {
    "on_recording_started",
    "on_recording_stopped",
    "on_transcript_ready",
    "on_summary_ready",
}
VALID_SETTING_TYPES = {"string", "number", "boolean", "select", "secret"}
ALLOWED_PERMISSIONS = {
    "calls:read",
    "calls:write",
    "audio:read",
    "live:read",
    "workspace:read",
    "workspace:write",
    "loops:read",
    "loops:write",
    "ai:complete",
    "secrets",
    "network",
}
ALLOWED_FILE_EXTS = {".toml", ".md", ".html", ".js", ".mjs", ".css", ".json", ".svg", ".png"}
MAX_FILE_BYTES = 512 * 1024


def fail(msg: str) -> None:
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def is_valid_slug(value: str) -> bool:
    return 2 <= len(value) <= 48 and bool(SLUG_RE.match(value))


def validate_permission(perm: str, ctx: str) -> None:
    if perm in ALLOWED_PERMISSIONS:
        return
    if perm.startswith("network:"):
        host = perm[len("network:") :]
        if host == "*" or (len(host) <= 253 and NETWORK_HOST_RE.match(host)):
            return
    fail(f"{ctx}: invalid permission '{perm}'")


def check_safe_rel_html(plugin_dir: Path, rel: str, field: str, ctx: str) -> None:
    if not rel or rel.startswith("/") or ".." in Path(rel).parts:
        fail(f"{ctx}: {field} '{rel}' must be a safe relative path")
    if not rel.endswith(".html"):
        fail(f"{ctx}: {field} '{rel}' must end with .html")
    target = plugin_dir / rel
    if not target.is_file():
        fail(f"{ctx}: {field} '{rel}' does not exist")


def check_reviewable_sources(plugin_dir: Path, ctx: str) -> list[dict[str, object]]:
    files_meta: list[dict[str, object]] = []
    for path in sorted(plugin_dir.rglob("*")):
        if path.name.startswith("."):
            fail(f"{ctx}: hidden file '{path.relative_to(plugin_dir)}' is not allowed in plugins/")
        if path.is_symlink():
            fail(f"{ctx}: symlink '{path.relative_to(plugin_dir)}' is not allowed")
        if path.is_dir():
            continue
        rel = path.relative_to(plugin_dir).as_posix()
        if path.suffix.lower() not in ALLOWED_FILE_EXTS:
            fail(f"{ctx}: unsupported file type '{rel}'")
        raw = path.read_bytes()
        if len(raw) > MAX_FILE_BYTES:
            fail(f"{ctx}: file '{rel}' exceeds 512 KB limit")

        if path.suffix.lower() in {".html", ".js", ".mjs", ".css"}:
            try:
                text = raw.decode("utf-8")
            except UnicodeDecodeError:
                fail(f"{ctx}: '{rel}' must be valid UTF-8 text")
            if REMOTE_SCRIPT_RE.search(text):
                fail(f"{ctx}: '{rel}' references a remote script URL; bundle readable code locally")
            if path.suffix.lower() in {".js", ".mjs"}:
                for line_no, line in enumerate(text.splitlines(), 1):
                    if len(line) > 1000 and line.count(" ") < max(5, len(line) // 80):
                        fail(
                            f"{ctx}: '{rel}:{line_no}' appears minified; commit readable source instead"
                        )

        files_meta.append(
            {
                "path": rel,
                "sha256": hashlib.sha256(raw).hexdigest(),
                "bytes": len(raw),
            }
        )
    return files_meta


def validate_plugin_folder(plugin_dir: Path) -> dict[str, object]:
    folder_name = plugin_dir.name
    ctx = f"plugins/{folder_name}"
    toml_path = plugin_dir / "plugin.toml"
    readme_path = plugin_dir / "README.md"
    if not toml_path.is_file():
        fail(f"{ctx}: missing plugin.toml")
    if not readme_path.is_file():
        fail(f"{ctx}: missing README.md")

    try:
        manifest = tomllib.loads(toml_path.read_text(encoding="utf-8"))
    except Exception as exc:
        fail(f"{ctx}: invalid TOML in plugin.toml: {exc}")

    if manifest.get("schema_version") != 1:
        fail(f"{ctx}: schema_version must be 1")

    pid = manifest.get("id", "")
    if not isinstance(pid, str) or not is_valid_slug(pid) or pid in RESERVED_IDS:
        fail(f"{ctx}: invalid or reserved plugin id '{pid}'")
    if pid != folder_name:
        fail(f"{ctx}: id '{pid}' must match directory name '{folder_name}'")

    for req_str, max_len in [("name", 80), ("description", 400), ("author", 120)]:
        val = manifest.get(req_str, "")
        if not isinstance(val, str) or not (1 <= len(val.strip()) <= max_len):
            fail(f"{ctx}: '{req_str}' must be a non-empty string up to {max_len} chars")

    version = manifest.get("version", "")
    if not isinstance(version, str) or not SEMVER_RE.match(version):
        fail(f"{ctx}: invalid semver version '{version}'")

    min_ver = manifest.get("min_simstim_version")
    if min_ver is not None and (not isinstance(min_ver, str) or not SEMVER_RE.match(min_ver)):
        fail(f"{ctx}: invalid min_simstim_version '{min_ver}'")

    entry = manifest.get("entry", "index.html")
    if not isinstance(entry, str):
        fail(f"{ctx}: entry must be a string")
    check_safe_rel_html(plugin_dir, entry, "entry", ctx)

    bg_entry = manifest.get("background_entry")
    if bg_entry is not None:
        if not isinstance(bg_entry, str):
            fail(f"{ctx}: background_entry must be a string")
        check_safe_rel_html(plugin_dir, bg_entry, "background_entry", ctx)

    permissions = manifest.get("permissions", [])
    if not isinstance(permissions, list) or not all(isinstance(p, str) for p in permissions):
        fail(f"{ctx}: permissions must be a list of strings")
    for perm in permissions:
        validate_permission(perm, ctx)
    perm_set = set(permissions)

    hooks = manifest.get("hooks", [])
    if not isinstance(hooks, list) or not all(isinstance(h, str) for h in hooks):
        fail(f"{ctx}: hooks must be a list of strings")
    for hook in hooks:
        if hook not in VALID_HOOKS:
            fail(f"{ctx}: unknown hook '{hook}'")
        if hook in {"on_transcript_ready", "on_summary_ready"} and "calls:read" not in perm_set:
            fail(f"{ctx}: hook '{hook}' requires 'calls:read' in permissions")
        if (
            hook in {"on_recording_started", "on_recording_stopped"}
            and "calls:read" not in perm_set
            and "live:read" not in perm_set
        ):
            fail(f"{ctx}: hook '{hook}' requires 'live:read' or 'calls:read' in permissions")

    views = manifest.get("views", [])
    seen_views: set[str] = set()
    normalized_views = []
    for view in views:
        vid = view.get("id", "")
        slot = view.get("slot", "")
        title = view.get("title", "")
        if not is_valid_slug(vid) or vid in seen_views:
            fail(f"{ctx}: invalid or duplicate view id '{vid}'")
        seen_views.add(vid)
        if slot not in VALID_SLOTS:
            fail(f"{ctx}: invalid view slot '{slot}'")
        if not isinstance(title, str) or not (1 <= len(title.strip()) <= 48):
            fail(f"{ctx}: invalid view title '{title}'")
        entry_view: dict[str, object] = {"id": vid, "slot": slot, "title": title}
        if "icon" in view and view["icon"]:
            entry_view["icon"] = view["icon"]
        normalized_views.append(entry_view)

    actions = manifest.get("actions", [])
    seen_actions: set[str] = set()
    normalized_actions = []
    for action in actions:
        aid = action.get("id", "")
        slot = action.get("slot", "session.action")
        title = action.get("title", "")
        if not is_valid_slug(aid) or aid in seen_actions:
            fail(f"{ctx}: invalid or duplicate action id '{aid}'")
        seen_actions.add(aid)
        if slot != "session.action":
            fail(f"{ctx}: invalid action slot '{slot}'")
        if not isinstance(title, str) or not (1 <= len(title.strip()) <= 64):
            fail(f"{ctx}: invalid action title '{title}'")
        normalized_actions.append(
            {
                "id": aid,
                "slot": slot,
                "title": title,
                "allow_while_recording": bool(action.get("allow_while_recording", False)),
            }
        )

    settings = manifest.get("settings", [])
    seen_settings: set[str] = set()
    for setting in settings:
        key = setting.get("key", "")
        kind = setting.get("type", "")
        if not key or key in seen_settings:
            fail(f"{ctx}: invalid or duplicate setting key '{key}'")
        seen_settings.add(key)
        if kind not in VALID_SETTING_TYPES:
            fail(f"{ctx}: invalid setting type '{kind}'")
        if kind == "secret" and "secrets" not in perm_set:
            fail(f"{ctx}: secret setting '{key}' requires 'secrets' in permissions")

    files_meta = check_reviewable_sources(plugin_dir, ctx)

    entry_obj: dict[str, object] = {
        "id": pid,
        "name": manifest["name"],
        "version": version,
        "description": manifest["description"],
        "author": manifest["author"],
        "homepage": manifest.get("homepage"),
        "min_simstim_version": min_ver,
        "permissions": permissions,
        "hooks": hooks,
        "views": normalized_views,
        "actions": normalized_actions,
        "files": files_meta,
    }
    return entry_obj


def build_catalog() -> dict[str, object]:
    if not PLUGINS_DIR.is_dir():
        return {"schema_version": 1, "plugins": []}
    plugins = []
    for child in sorted(PLUGINS_DIR.iterdir()):
        if child.name.startswith(".") or not child.is_dir():
            continue
        plugins.append(validate_plugin_folder(child))
    return {"schema_version": 1, "plugins": plugins}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--write",
        action="store_true",
        help="Write plugins/index.json instead of checking that it is current.",
    )
    args = parser.parse_args()

    catalog = build_catalog()
    rendered = json.dumps(catalog, indent=2, ensure_ascii=False) + "\n"

    if args.write:
        INDEX_PATH.write_text(rendered, encoding="utf-8")
        print(f"Wrote {INDEX_PATH.relative_to(REPO_ROOT)} ({len(catalog['plugins'])} plugins).")
        return

    if not INDEX_PATH.is_file():
        fail("plugins/index.json is missing; run 'python3 scripts/checks/validate-plugins.py --write'")
    actual = INDEX_PATH.read_text(encoding="utf-8")
    if actual != rendered:
        fail(
            "plugins/index.json is out of date; run 'python3 scripts/checks/validate-plugins.py --write'"
        )
    print(f"Validated {len(catalog['plugins'])} plugins and plugins/index.json.")


if __name__ == "__main__":
    main()
