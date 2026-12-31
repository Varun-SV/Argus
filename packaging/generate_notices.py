#!/usr/bin/env python3
"""Generate THIRD_PARTY_NOTICES.txt for bundled Argus binary distributions."""
from __future__ import annotations

import argparse
from collections import deque
from collections.abc import Sequence
import importlib.metadata as importlib_metadata
from pathlib import Path
import re

# Build/test-only distributions not seeded from dependency metadata unless
# actually detected inside a built bundle via --bundle.
_EXCLUDED_DISTS = frozenset({
    "altgraph",
    "argus-app-testing",
    "build",
    "delocate",
    "docutils",
    "id",
    "iniconfig",
    "keyring",
    "nh3",
    "pefile",
    "pip",
    "pluggy",
    "pyinstaller",
    "pyinstaller-hooks-contrib",
    "pyproject-hooks",
    "pytest",
    "pywin32-ctypes",
    "readme-renderer",
    "requests-toolbelt",
    "rfc3986",
    "ruff",
    "setuptools",
    "setuptools-scm",
    "twine",
    "vcs-versioning",
    "wheel",
})

_FORBIDDEN_MODULES = frozenset({
    "pyinstaller",
    "pytest",
    "_pytest",
    "adodbapi",
    "autocommand",
    "setuptools",
    "pkg_resources",
    "_distutils_hack",
})

_REQ_NAME_RE = re.compile(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)")


def _normalize_name(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _parse_req_name(spec: str) -> str | None:
    match = _REQ_NAME_RE.match(spec)
    return _normalize_name(match.group(1)) if match else None


def _is_dev_extra(spec: str) -> bool:
    if ";" not in spec:
        return False
    marker = spec.split(";", 1)[1]
    return bool(re.search(r"""extra\s*==\s*['"]dev['"]""", marker))


def _build_distribution_index() -> tuple[
    dict[str, importlib_metadata.Distribution],
    dict[str, set[str]],
    dict[str, set[str]],
    dict[str, str],
]:
    by_name: dict[str, importlib_metadata.Distribution] = {}
    mod_to_dists: dict[str, set[str]] = {}
    rel_to_dists: dict[str, set[str]] = {}
    dist_info_to_dist: dict[str, str] = {}

    for dist in importlib_metadata.distributions():
        name = dist.metadata.get("Name")
        if not name:
            continue
        dist_key = _normalize_name(name)
        by_name[dist_key] = dist
        for rel in dist.files or ():
            posix = rel.as_posix()
            if posix.startswith(".."):
                continue
            rel_to_dists.setdefault(posix, set()).add(dist_key)
            if ".dist-info/" in posix:
                dist_info_to_dist[posix.split("/", 1)[0]] = dist_key
                continue
            if ".data/" in posix:
                continue
            if posix.endswith("/__init__.py"):
                mod = posix[: -len("/__init__.py")].replace("/", ".")
            elif posix.endswith(".py"):
                mod = posix[:-3].replace("/", ".")
            elif posix.endswith((".pyd", ".so")):
                mod = posix.split(".", 1)[0].replace("/", ".")
            else:
                continue
            mod_to_dists.setdefault(mod, set()).add(dist_key)

    return by_name, mod_to_dists, rel_to_dists, dist_info_to_dist


def _inspect_bundle_contents(bundle_path: Path) -> tuple[set[str], set[str]]:
    from PyInstaller.archive.readers import ArchiveReadError, CArchiveReader

    if not bundle_path.is_file():
        raise RuntimeError(f"Bundle executable not found: {bundle_path}")

    archive = None
    candidates = [bundle_path, bundle_path.with_suffix(".pkg")]
    if bundle_path.parent.name == "MacOS":
        candidates.append(bundle_path.parent.parent / "Resources" / f"{bundle_path.name}.pkg")
    last_err: Exception | None = None
    for candidate in candidates:
        if not candidate.is_file():
            continue
        try:
            archive = CArchiveReader(str(candidate))
            break
        except ArchiveReadError as exc:
            last_err = exc
    if archive is None:
        raise RuntimeError(f"Unable to read PyInstaller archive from {bundle_path}: {last_err}")

    file_paths: set[str] = set(archive.toc.keys())
    pyz_modules: set[str] = set()
    if "PYZ.pyz" in archive.toc:
        pyz = archive.open_embedded_archive("PYZ.pyz")
        pyz_modules.update(pyz.toc.keys())

    support_dirs = [bundle_path.parent / "_internal"]
    if bundle_path.parent.name == "MacOS":
        support_dirs.extend([
            bundle_path.parent.parent / "Frameworks",
            bundle_path.parent.parent / "Resources",
        ])
    for support_dir in support_dirs:
        if support_dir.is_dir():
            for item in support_dir.rglob("*"):
                file_paths.add(item.relative_to(support_dir).as_posix())

    return pyz_modules, file_paths


def _check_forbidden_modules(bundle_label: str, pyz_modules: set[str], file_paths: set[str]) -> None:
    violations: set[str] = set()
    for mod in pyz_modules:
        for part in mod.split("."):
            if part.lower() in _FORBIDDEN_MODULES:
                violations.add(mod)
                break
    for rel in file_paths:
        norm = rel.replace("\\", "/").strip("/")
        for part in norm.split("/"):
            lower = part.lower()
            stem = lower.split(".", 1)[0]
            if (
                lower in _FORBIDDEN_MODULES
                or stem in _FORBIDDEN_MODULES
                or any(lower.startswith(f"{name}-") for name in _FORBIDDEN_MODULES)
            ):
                violations.add(norm)
                break
    if violations:
        sample = ", ".join(sorted(violations)[:20])
        raise RuntimeError(f"Forbidden module(s) bundled in {bundle_label}: {sample}")


def _resolve_bundled_distributions(
    pyz_modules: set[str],
    file_paths: set[str],
    mod_to_dists: dict[str, set[str]],
    rel_to_dists: dict[str, set[str]],
    dist_info_to_dist: dict[str, str],
) -> set[str]:
    matched: set[str] = set()
    for mod in pyz_modules:
        candidate = mod
        while candidate:
            if candidate in mod_to_dists:
                matched.update(mod_to_dists[candidate])
            if "." not in candidate:
                break
            candidate = candidate.rsplit(".", 1)[0]

    for rel in file_paths:
        norm = rel.replace("\\", "/").lstrip("/")
        if norm in rel_to_dists:
            matched.update(rel_to_dists[norm])
        top = norm.split("/", 1)[0]
        if top in dist_info_to_dist:
            matched.add(dist_info_to_dist[top])
        if norm.endswith((".py", ".pyd", ".so")):
            mod_name = norm[:-3].replace("/", ".") if norm.endswith(".py") else norm.split(".", 1)[0].replace("/", ".")
            if mod_name in mod_to_dists:
                matched.update(mod_to_dists[mod_name])

    matched.discard("argus-app-testing")
    return matched


def _runtime_distributions(bundle_paths: Sequence[Path] = ()) -> list[importlib_metadata.Distribution]:
    by_name, mod_to_dists, rel_to_dists, dist_info_to_dist = _build_distribution_index()

    selected: dict[str, importlib_metadata.Distribution] = {}
    queue: deque[str] = deque()

    # Seed from argus-app-testing non-dev requirements plus optional runtime deps
    # (networkx, colorama used by werkzeug/pygments without Requires-Dist).
    root = by_name.get("argus-app-testing")
    if root is not None:
        for req in root.requires or ():
            if _is_dev_extra(req):
                continue
            dep = _parse_req_name(req)
            if dep and dep not in _EXCLUDED_DISTS:
                queue.append(dep)
    for extra_seed in ("networkx", "colorama"):
        if extra_seed in by_name:
            queue.append(extra_seed)

    while queue:
        key = queue.popleft()
        if key in selected or key in _EXCLUDED_DISTS:
            continue
        dist = by_name.get(key)
        if dist is None:
            continue
        selected[key] = dist
        for req in dist.requires or ():
            if ";" in req and re.search(r"""extra\s*==""", req.split(";", 1)[1]):
                continue
            dep = _parse_req_name(req)
            if dep and dep not in selected and dep not in _EXCLUDED_DISTS:
                queue.append(dep)

    for bundle_path in bundle_paths:
        pyz_modules, file_paths = _inspect_bundle_contents(bundle_path)
        _check_forbidden_modules(str(bundle_path), pyz_modules, file_paths)
        for dist_key in _resolve_bundled_distributions(
            pyz_modules, file_paths, mod_to_dists, rel_to_dists, dist_info_to_dist
        ):
            dist = by_name.get(dist_key)
            if dist is not None:
                selected[dist_key] = dist

    return sorted(selected.values(), key=lambda d: _normalize_name(d.metadata.get("Name", "")))


def _notice_files(dist: importlib_metadata.Distribution) -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    for rel in sorted(dist.files or (), key=lambda p: str(p)):
        posix = rel.as_posix()
        parts = posix.lower().split("/")
        # Exclude unused adodbapi (LGPL-2.1), which is excluded from frozen builds.
        if "adodbapi" in parts:
            continue
        is_license_dir = "licenses" in parts
        name_lower = parts[-1]
        is_notice_name = any(
            name_lower.startswith(prefix)
            for prefix in ("license", "copying", "notice", "authors")
        )
        if not (is_license_dir or is_notice_name):
            continue
        if name_lower.endswith((".pyc", ".pyo", ".dll", ".pyd", ".so", ".exe")):
            continue
        try:
            text = Path(dist.locate_file(rel)).read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            continue
        if text:
            out.append((posix, text))
    return out


def render_notices(bundle_paths: Sequence[Path] = ()) -> str:
    sections: list[str] = [
        "Argus Third-Party Software & Font Notices",
        "=========================================",
        "",
        "Argus itself is licensed under the MIT License (see LICENSE).",
        "Binary distributions bundle third-party open-source packages, fonts, and",
        "runtime components whose licenses and copyright notices are reproduced below.",
        "",
        "------------------------------------------------------------------------",
        "PyInstaller Bootloader & Runtime Hooks",
        "------------------------------------------------------------------------",
        "Executable packaging uses PyInstaller (GPL-2.0-or-later with Bootloader",
        "Exception, permitting distribution of MIT-licensed frozen executables).",
        "Bundled PyInstaller runtime hooks (_pyinstaller_hooks_contrib/rthooks) are",
        "licensed under the Apache License, Version 2.0.",
        "",
        "------------------------------------------------------------------------",
        "Bundled Web Fonts (SIL Open Font License 1.1)",
        "------------------------------------------------------------------------",
        "IBM Plex Mono, IBM Plex Sans, and Newsreader fonts in argus/gui/web/fonts/",
        "are licensed under the SIL Open Font License 1.1 (see OFL-*.txt in",
        "_internal/argus/gui/web/fonts/).",
        "",
    ]

    for dist in _runtime_distributions(bundle_paths=bundle_paths):
        name = dist.metadata.get("Name", "unknown")
        version = dist.metadata.get("Version", "")
        license_expr = (
            dist.metadata.get("License-Expression")
            or dist.metadata.get("License")
            or "See notice text"
        ).strip().splitlines()[0]
        sections.append("------------------------------------------------------------------------")
        sections.append(f"{name} {version} — License: {license_expr}")
        sections.append("------------------------------------------------------------------------")
        files = _notice_files(dist)
        if not files:
            sections.append(f"(Declared in package metadata: {license_expr})")
            sections.append("")
        else:
            for rel, text in files:
                sections.append(f"[{rel}]")
                sections.append(text)
                sections.append("")

    return "\n".join(sections).rstrip() + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--bundle",
        action="append",
        default=[],
        type=Path,
        dest="bundles",
        help="Path to a frozen PyInstaller executable to verify and union bundled distributions.",
    )
    args = parser.parse_args()
    try:
        rendered = render_notices(bundle_paths=args.bundles)
    except RuntimeError as exc:
        raise SystemExit(f"error: {exc}") from exc
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(rendered, encoding="utf-8")


if __name__ == "__main__":
    main()
