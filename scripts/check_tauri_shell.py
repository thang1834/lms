#!/usr/bin/env python3
"""Validate the Tauri shell spike without a native toolchain.

CI has no webkit/Android/iOS toolchain for a real Tauri build, so this
check guards what can be proven anywhere: both shell configs parse,
identifiers/versions agree across package.json, Cargo.toml and
tauri.conf.json, capabilities stay least-privilege, the shared frontend
path exists in the monorepo layout, and no signing secret or updater
key material sneaks into the shells. A green run does NOT mean the app
builds or runs on a device; that needs the native spike slices.
"""
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SHELLS = ("desktop", "mobile")
errors = []


def check(condition, message):
    if not condition:
        errors.append(message)


for shell in SHELLS:
    base = ROOT / "apps" / shell
    package = json.loads((base / "package.json").read_text())
    config = json.loads((base / "src-tauri" / "tauri.conf.json").read_text())
    capability = json.loads(
        (base / "src-tauri" / "capabilities" / "default.json").read_text()
    )
    cargo = (base / "src-tauri" / "Cargo.toml").read_text()

    check(package["name"] == f"@lms/{shell}", f"{shell}: package name")
    check(
        package["version"] == config["version"],
        f"{shell}: package/tauri version mismatch",
    )
    check(
        re.search(rf'^version = "{re.escape(config["version"])}"', cargo, re.M)
        is not None,
        f"{shell}: Cargo version mismatch",
    )
    check(
        config["identifier"].endswith(f".{shell}"),
        f"{shell}: identifier must end with .{shell}",
    )
    check(
        config["build"]["frontendDist"] == "../../web/.output/public",
        f"{shell}: frontendDist must wrap the shared web build",
    )
    check(
        "run generate" in config["build"]["beforeBuildCommand"],
        f"{shell}: beforeBuildCommand must static-generate the web app "
        "(SSR build output has no index.html for the shell)",
    )
    check((ROOT / "apps" / "web" / "nuxt.config.ts").exists(), "web app missing")
    check(
        capability["permissions"] == ["core:default"],
        f"{shell}: capability must stay least-privilege in the spike",
    )
    check(
        'tauri = { version = "2"' in cargo,
        f"{shell}: Tauri major version must stay 2 (ADR-0009)",
    )
    # No signing/updater material may be committed before the owner
    # chooses providers and keys (app-release-rules section 3.3).
    shell_text = "\n".join(
        p.read_text(errors="ignore")
        for p in base.rglob("*")
        if p.is_file() and p.suffix in {".json", ".toml", ".rs"}
    )
    for marker in ("privateKey", "TAURI_SIGNING", "keystore", "BEGIN PRIVATE"):
        check(marker not in shell_text, f"{shell}: secret marker {marker!r} present")

shared = json.loads((ROOT / "packages" / "shared" / "package.json").read_text())
check(shared["name"] == "@lms/shared", "shared package name")
check(
    (ROOT / "packages" / "shared" / "src" / "platform.ts").exists(),
    "platform abstraction missing",
)

if errors:
    print("Tauri shell check FAILED:")
    print("\n".join(f"- {error}" for error in errors))
    sys.exit(1)
print("Tauri shell check OK: desktop + mobile configs, versions, capabilities")
