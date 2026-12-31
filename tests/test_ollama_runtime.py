"""No tests here touch the real app, local profile or browser."""

from unittest.mock import Mock

import pytest

from argus.gui import ollama_runtime as runtime


@pytest.fixture
def desktop(tmp_path, monkeypatch):
    root = tmp_path / "Local AppData"
    app = root / "Programs" / "Ollama" / "ollama app.exe"
    app.parent.mkdir(parents=True)

    def known_folder(hwnd, folder, token, flags, buffer):
        assert folder == 0x1C  # CSIDL_LOCAL_APPDATA
        buffer.value = str(root)
        return 0

    windows = Mock()
    windows.shell32.SHGetFolderPathW.side_effect = known_folder
    launch, browse = Mock(), Mock(return_value=True)
    monkeypatch.setattr(runtime, "_WINDOWS", True)
    monkeypatch.setattr(runtime.ctypes, "windll", windows, raising=False)
    monkeypatch.setattr(runtime.subprocess, "Popen", launch)
    monkeypatch.setattr(runtime.webbrowser, "open", browse)
    return app, launch, browse


def test_detection_does_not_launch_and_start_only_opens_desktop_app(desktop):
    app, launch, browse = desktop
    app.touch()
    assert runtime.info() == {"installed": True, "can_start": True, "can_install": False}
    launch.assert_not_called()
    assert not runtime.open_download()["ok"]
    browse.assert_not_called()
    assert runtime.start() == {"ok": True}
    launch.assert_called_once()
    assert launch.call_args.args == ([str(app)],)
    assert launch.call_args.kwargs["executable"] == str(app)
    assert launch.call_args.kwargs["cwd"] == str(app.parent)
    assert launch.call_args.kwargs["shell"] is False


def test_no_fallback_to_path_env_project_or_cli(desktop, tmp_path, monkeypatch):
    app, launch, browse = desktop
    app.with_name("ollama.exe").touch()
    project = tmp_path / "project"
    spoof = project / "Programs" / "Ollama" / app.name
    spoof.parent.mkdir(parents=True)
    spoof.touch()
    monkeypatch.chdir(spoof.parent)
    monkeypatch.setenv("LOCALAPPDATA", str(project))
    monkeypatch.setenv("PATH", str(spoof.parent))
    assert runtime.info() == {"installed": False, "can_start": False, "can_install": True}
    assert not runtime.start()["ok"]
    launch.assert_not_called()
    browse.assert_not_called()
    assert runtime.open_download() == {"ok": True}
    browse.assert_called_once_with("https://ollama.com/download/windows")


def test_unresolved_known_folder_cannot_launch_from_working_directory(desktop, monkeypatch):
    app, launch, _ = desktop
    app.touch()
    monkeypatch.chdir(app.parents[2])
    runtime.ctypes.windll.shell32.SHGetFolderPathW.side_effect = None
    runtime.ctypes.windll.shell32.SHGetFolderPathW.return_value = 0
    assert not runtime.start()["ok"]
    launch.assert_not_called()


def test_launch_and_browser_failures_are_safe(desktop):
    app, launch, browse = desktop
    app.touch()
    launch.side_effect = PermissionError("private path")
    outcome = runtime.start()
    assert not outcome["ok"] and "private" not in outcome["error"]
    app.unlink()
    browse.return_value = False
    assert not runtime.open_download()["ok"]
    browse.side_effect = runtime.webbrowser.Error("private path")
    outcome = runtime.open_download()
    assert not outcome["ok"] and "private" not in outcome["error"]


def test_non_windows_offers_only_official_download_page(desktop, monkeypatch):
    app, launch, browse = desktop
    app.touch()
    monkeypatch.setattr(runtime, "_WINDOWS", False)
    assert not runtime.info()["can_start"]
    assert not runtime.start()["ok"]
    launch.assert_not_called()
    assert runtime.open_download()["ok"]
    browse.assert_called_once_with("https://ollama.com/download")
