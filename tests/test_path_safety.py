"""Links on the way to the user's own folders are the system's; links below them are refused (ARG-31).

On Windows the links are junctions, which need no special rights.
"""
from __future__ import annotations

import os
import subprocess
from pathlib import Path
from types import SimpleNamespace

import pytest

from argus import _path_safety
from argus._path_safety import has_redirected_ancestor, is_redirected_path, user_folders
from argus.capsule.base import CapsuleError
from argus.capsule.permissions import ensure_private_directory
from argus.gui.app import ArgusAPI
from argus.gui.project_settings import update_knowledge
from argus.gui.state import ProjectLease, gui_state_root
from argus.secrets import ArgusSecretStore, SecretStoreError, default_secret_dir

REF = "secret://argus/test/key"
CHATS = [{"id": "c1", "title": "Kept", "msgs": []}]


def redirect(link: Path, target: Path) -> Path:
    if os.name == "nt":
        subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(target)],
                       check=True, capture_output=True)
    else:
        link.symlink_to(target, target_is_directory=True)
    assert is_redirected_path(link)
    return link


def live_in(monkeypatch, home: Path) -> Path:
    """Make ``home`` this user's home, with every other folder at its usual place."""
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("USERPROFILE", str(home))
    for name in ("XDG_DATA_HOME", "XDG_STATE_HOME", "ARGUS_GUI_STATE_DIR"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("APPDATA", str(home / "AppData" / "Roaming"))
    monkeypatch.setenv("LOCALAPPDATA", str(home / "AppData" / "Local"))
    return home


@pytest.fixture(params=["home is a link", "a folder above home is a link"])
def linked_home(request, tmp_path, monkeypatch):
    """The home folder as the user reaches it, and where it really is."""
    disk = tmp_path / "other-disk"
    (disk / "me").mkdir(parents=True)
    home = (redirect(tmp_path / "me", disk / "me") if request.param == "home is a link"
            else redirect(tmp_path / "home", disk) / "me")
    return live_in(monkeypatch, home), disk / "me"


def test_the_app_works_when_home_is_reached_through_a_link(linked_home):
    home, real = linked_home
    ArgusSecretStore().set(REF, "kept")
    assert ArgusSecretStore().get(REF) == "kept"
    assert list(real.rglob("secrets.sqlite3"))

    project = home / "work" / "app"
    project.mkdir(parents=True)
    ProjectLease(project).close()
    api = ArgusAPI(project)
    assert api.init_project()["ok"]
    assert api.save_conversations(CHATS)["ok"]
    assert [chat["title"] for chat in ArgusAPI(project).load_conversations()] == ["Kept"]
    opened = []
    api._project_opener = lambda folder: opened.append(folder) or {"ok": True}
    assert api.open_workspace()["ok"] and (opened[0] / ".argus").is_dir()

    ensure_private_directory(home / ".argus" / "capsules")
    assert (real / ".argus" / "capsules").is_dir()
    update_knowledge({}, {"type": "json", "persist_dir": str(home / "memory")}, project.resolve())


def test_a_key_saved_at_the_real_folder_is_read_through_the_link(tmp_path, monkeypatch):
    real = tmp_path / "real"
    real.mkdir()
    live_in(monkeypatch, real)
    ArgusSecretStore().set(REF, "kept")
    live_in(monkeypatch, redirect(tmp_path / "link", real))
    assert ArgusSecretStore().get(REF) == "kept"


def test_an_application_data_folder_can_be_a_link(tmp_path, monkeypatch):
    home = live_in(monkeypatch, tmp_path / "me")
    for index, folder in enumerate({default_secret_dir().parent.parent, gui_state_root().parent}):
        moved = tmp_path / f"moved-{index}"
        moved.mkdir()
        folder.parent.mkdir(parents=True, exist_ok=True)
        redirect(folder, moved)
    ArgusSecretStore().set(REF, "kept")
    assert ArgusSecretStore().get(REF) == "kept"
    project = home / "app"
    project.mkdir()
    ProjectLease(project).close()


def test_a_state_folder_below_a_link_is_accepted_but_is_no_link_itself(tmp_path, monkeypatch):
    outside, project = tmp_path / "outside", tmp_path / "app"
    outside.mkdir()
    project.mkdir()
    link = redirect(tmp_path / "link", outside)
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(link / "state"))
    ProjectLease(project).close()
    assert (outside / "state" / "window-locks").is_dir()
    for spelling in (str(link), str(link) + os.sep, os.path.join(str(link), ".")):
        monkeypatch.setenv("ARGUS_GUI_STATE_DIR", spelling)
        with pytest.raises(OSError, match="symlink or reparse point"):
            ProjectLease(project)
    assert not (outside / "window-locks").exists()


def test_links_below_the_users_folders_are_refused(linked_home, tmp_path):
    home, _ = linked_home
    outside, project = tmp_path / "outside", home / "app"
    outside.mkdir()
    project.mkdir()

    # Argus's own folder in the application-data folder.
    secrets = default_secret_dir()
    secrets.parent.parent.mkdir(parents=True)
    redirect(secrets.parent, outside)
    with pytest.raises(SecretStoreError, match="symlink or reparse point"):
        ArgusSecretStore().set(REF, "value")

    state = gui_state_root()
    if not is_redirected_path(state):  # one folder holds both on macOS
        state.parent.mkdir(parents=True, exist_ok=True)
        redirect(state, outside)
    with pytest.raises(OSError, match="symlink or reparse point"):
        ProjectLease(project)
    assert ArgusAPI(project).save_conversations(CHATS)["ok"] is False

    # Any other folder in home.
    link = redirect(home / "elsewhere", outside)
    assert has_redirected_ancestor(link) and has_redirected_ancestor(link / "new" / "deeper")
    with pytest.raises(CapsuleError, match="directory"):
        ensure_private_directory(link / "capsules")
    with pytest.raises(ValueError, match="without links"):
        update_knowledge({}, {"type": "json", "persist_dir": str(link / "memory")}, project.resolve())
    assert not list(outside.iterdir())


def test_a_private_folder_is_no_link_even_where_links_are_accepted(tmp_path, monkeypatch):
    (tmp_path / "real").mkdir()
    home = live_in(monkeypatch, redirect(tmp_path / "me", tmp_path / "real"))
    assert not has_redirected_ancestor(home)
    with pytest.raises(CapsuleError, match="directory"):
        ensure_private_directory(home)


def test_every_folder_argus_uses_lies_in_a_user_folder(tmp_path, monkeypatch):
    live_in(monkeypatch, tmp_path)
    assert default_secret_dir().parent.parent in user_folders()
    assert gui_state_root().parent in user_folders()
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "chosen" / "state"))
    assert tmp_path / "chosen" in user_folders()
    assert tmp_path / "chosen" / "state" not in user_folders()
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", "relative/state")
    assert all(folder.is_absolute() for folder in user_folders())


@pytest.mark.skipif(os.name == "nt", reason="POSIX file ownership")
def test_a_link_that_someone_else_placed_is_refused(linked_home, monkeypatch):
    home, _ = linked_home
    assert not has_redirected_ancestor(home / "x")
    lstat = os.lstat

    def owned_by_another_user(path, *args, **kwargs):
        info = lstat(path, *args, **kwargs)
        return SimpleNamespace(st_mode=info.st_mode, st_uid=os.getuid() + 4321)

    monkeypatch.setattr(_path_safety.os, "lstat", owned_by_another_user)
    assert has_redirected_ancestor(home / "x")
