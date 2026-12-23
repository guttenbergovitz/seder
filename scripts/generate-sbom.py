#!/usr/bin/env python3
"""Generate a deterministic CycloneDX 1.5 JSON SBOM from Cargo.lock via cargo metadata.

Usage:
    python3 scripts/generate-sbom.py <output.cdx.json> [version]
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path


def build_sbom(version_override: str | None) -> dict:
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"],
        text=True,
    )
    meta = json.loads(raw)
    ws_ids = set(meta["workspace_members"])

    root_version = version_override
    if not root_version:
        for pkg in meta["packages"]:
            if pkg["id"] in ws_ids and pkg["name"] == "api":
                root_version = pkg["version"]
                break
    root_version = root_version or "0.0.0"

    components = []
    seen: set[tuple[str, str]] = set()
    for pkg in sorted(
        meta["packages"], key=lambda p: (p["name"].lower(), p["version"])
    ):
        if pkg["id"] in ws_ids:
            continue
        key = (pkg["name"], pkg["version"])
        if key in seen:
            continue
        seen.add(key)

        component: dict = {
            "type": "library",
            "name": pkg["name"],
            "version": pkg["version"],
            "purl": f"pkg:cargo/{pkg['name']}@{pkg['version']}",
        }
        if pkg.get("license"):
            component["licenses"] = [{"expression": pkg["license"]}]
        if pkg.get("repository"):
            component["externalReferences"] = [
                {"type": "vcs", "url": pkg["repository"]}
            ]
        components.append(component)

    # Also record the vendored/bundled admin editor packages from package.json.
    pkg_json = Path("crates/api/frontend/package.json")
    if pkg_json.is_file():
        frontend = json.loads(pkg_json.read_text(encoding="utf-8"))
        for name, ver in sorted(frontend.get("dependencies", {}).items()):
            clean_ver = ver.lstrip("^~")
            components.append(
                {
                    "type": "library",
                    "name": name,
                    "version": clean_ver,
                    "purl": f"pkg:npm/{name.replace('@', '%40')}@{clean_ver}",
                    "licenses": [{"expression": "MIT"}],
                }
            )

    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "seder",
                "version": root_version,
                "licenses": [{"expression": "MIT OR Apache-2.0"}],
            }
        },
        "components": components,
    }


def main(argv: list[str]) -> int:
    if len(argv) < 2 or len(argv) > 3:
        print(
            "usage: generate-sbom.py <output.cdx.json> [version]",
            file=sys.stderr,
        )
        return 2
    out_path = Path(argv[1])
    version_override = argv[2] if len(argv) == 3 else None
    sbom = build_sbom(version_override)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(
        json.dumps(sbom, indent=2, sort_keys=False) + "\n", encoding="utf-8"
    )
    print(f"Wrote CycloneDX SBOM ({len(sbom['components'])} components) to {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
