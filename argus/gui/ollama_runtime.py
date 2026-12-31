"""On-demand access to the standard Windows Ollama desktop installation."""

from __future__ import annotations

import ctypes
import subprocess
import sys
import webbrowser
from pathlib import Path

_WINDOWS = sys.platform == "win32"
_CSIDL_LOCAL_APPDATA = 0x1C


def _desktop_app() -> Path | None:
    """Use the Windows known folder, never the project, environment or PATH."""
    if not _WINDOWS:
        return None
    try:
        folder = ctypes.create_unicode_buffer(260)  # SHGetFolderPathW requires MAX_PATH.
        if ctypes.windll.shell32.SHGetFolderPathW(None, _CSIDL_LOCAL_APPDATA, None, 0, folder):
            return None
        root = Path(folder.value)
        if not root.is_absolute():
            return None
        app = root.resolve(strict=True) / "Programs" / "Ollama" / "ollama app.exe"
        # Do not follow links or junctions into another installation or workspace.
        if app.is_file() and app.resolve(strict=True) == app:
            return app
    except (OSError, RuntimeError):
        return None
    return None


def info() -> dict:
    installed = _desktop_app() is not None
    return {"installed": installed, "can_start": installed, "can_install": not installed}


def start() -> dict:
    """Request launch on a button click. The caller checks server readiness separately."""
    app = _desktop_app()
    if app is None:
        return {
            "ok": False,
            "error": "Ollama was not found in its default Windows location. "
            "If already installed, open Ollama manually.",
        }
    try:
        subprocess.Popen(
            [str(app)],
            executable=str(app),
            cwd=str(app.parent),
            shell=False,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    except OSError:
        return {"ok": False, "error": "Could not start Ollama. Try opening it from the Start menu."}
    return {"ok": True}


def open_download() -> dict:
    """Open the official download page only. Installation remains a user action."""
    if _desktop_app() is not None:
        return {"ok": False, "error": "Ollama is already installed. Choose Start Ollama."}
    url = "https://ollama.com/download/windows" if _WINDOWS else "https://ollama.com/download"
    try:
        if webbrowser.open(url):
            return {"ok": True}
    except (OSError, webbrowser.Error):
        pass
    return {"ok": False, "error": f"Could not open the browser. Visit {url} to download Ollama."}
