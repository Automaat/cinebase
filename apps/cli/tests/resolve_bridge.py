"""Exercise the generated bridge with synthetic media and an in-memory SDK."""

import hashlib
import io
import json
import os
import runpy
import subprocess
import sys
import wave
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock, call, patch

root = Path(sys.argv[1])
bridge = runpy.run_path(str(root / "resolve.py"))
data = bridge["check"](root)


def run_bridge(*args):
    result = subprocess.run(
        [sys.executable, "-B", root / "resolve.py", *args],
        check=False,
        capture_output=True,
        text=True,
    )
    assert str(root.parent) not in result.stderr + result.stdout
    assert "Traceback" not in result.stderr + result.stdout
    return result


def offline_checks():
    sdk = root / "DaVinciResolveScript.py"
    sdk.write_text("raise AssertionError('SDK imported')", encoding="utf-8")
    manifest = root / "handoff.json"
    original = manifest.read_bytes()
    stem = root / "Dialogue.wav"
    audio = stem.read_bytes()
    try:
        assert run_bridge().returncode == 0
        assert data["formats"]["vertical"] == [2160, 3840]
        assert data["media"]["3-full"]["path"] == "still-3-full.png"
        proxy = root / data["media"]["1"]["proxy"]
        encoded = proxy.read_bytes()
        try:
            proxy.write_bytes(b"damaged")
            result = run_bridge()
            assert result.returncode and "Media changed since export" in result.stderr
        finally:
            proxy.write_bytes(encoded)
        for path, field, value, reason in [
            (data["shots"][2], "at", 1, "Bad cut"),
            (data["shots"][2], "media", "1", "Bad cut"),
            (data["shots"][2]["shot"], "start_ms", 1094, "camera duration"),
            (data["media"]["2"], "indexed_duration_ms", 2071, "duration mismatch"),
            (data["audio"][0], "at_frame", 119, "Bad audio range"),
            (data["formats"], "vertical", [3840, 2160], "dimensions"),
            (data["media"]["2"], "path", "private-missing.mp4", "Missing checksum"),
        ]:
            previous = path[field]
            path[field] = value
            manifest.write_text(json.dumps(data), encoding="utf-8")
            path[field] = previous
            result = run_bridge()
            assert result.returncode and reason in result.stderr
            assert "private-missing" not in result.stderr

        with wave.open(str(stem), "wb") as wav:
            wav.setparams((2, 2, 48000, 0, "NONE", "NONE"))
            wav.writeframes(bytes((data["frames"] - 1) * 1600 * 4))
        invalid = json.loads(original)
        invalid["sha256"][stem.name] = hashlib.sha256(stem.read_bytes()).hexdigest()
        manifest.write_text(json.dumps(invalid), encoding="utf-8")
        result = run_bridge()
        assert result.returncode and "Stem length" in result.stderr

        manifest.unlink()
        assert run_bridge().returncode
        with (
            patch.object(sys, "platform", "offline"),
            patch.object(sys, "path", [str(root)]),
            patch.object(sys, "argv", ["resolve.py", "--diagnose"]),
            patch.object(sys, "stdout", new_callable=io.StringIO) as stdout,
        ):
            bridge["main"]()
        report = json.loads(stdout.getvalue())
        assert report["scripting_module"] == "found"
        assert report["live_connection"] == "unverified"
        assert str(root) not in stdout.getvalue()
        with TemporaryDirectory(dir=root) as directory:
            blocked = Path(directory)
            blocked.chmod(0)
            try:
                with (
                    patch.object(sys, "platform", "offline"),
                    patch.object(sys, "path", [directory, str(root)]),
                ):
                    assert bridge["diagnose"]()["scripting_module"] == "found"
            finally:
                blocked.chmod(0o700)
    finally:
        manifest.write_bytes(original)
        stem.write_bytes(audio)
        sdk.unlink()


def import_failures():
    sdk = root / "DaVinciResolveScript.py"
    unavailable = "Resolve scripting unavailable"
    try:
        for source, expected in (
            ("def scriptapp(name): return None", unavailable),
            ("def scriptapp(name): raise RuntimeError('private-media')", unavailable),
            ("raise ImportError('private-library')", unavailable),
            ("def scriptapp(name): return object()", "Resolve project import failed"),
            (
                """class App:
    def GetProjectManager(self): return self
    def GetCurrentProject(self): return None
    def GetProjectListInCurrentFolder(self): raise RuntimeError('private-media')
def scriptapp(name): return App()
""",
                "Resolve project import failed",
            ),
            (
                """class App:
    def GetProjectManager(self): return None
def scriptapp(name): return App()
""",
                "Project manager unavailable",
            ),
        ):
            sdk.write_text(source, encoding="utf-8")
            result = run_bridge("--create-new", "vertical")
            assert result.returncode and not result.stdout
            assert result.stderr.strip() == expected
    finally:
        sdk.unlink(missing_ok=True)


offline_checks()
import_failures()
with (
    patch.object(sys, "platform", "darwin"),
    patch.object(sys, "path", []),
    patch("os.access", return_value=True),
    patch.object(Path, "is_file", autospec=True) as installed,
):
    installed.side_effect = lambda path: path.name == "Resolve"
    assert bridge["diagnose"]() == {
        "resolve": "found",
        "scripting_module": "not found",
        "native_mcp": "not found",
        "live_connection": "unverified",
        "voice_isolation": "unverified",
    }
    installed.side_effect = lambda path: path.name == "ResolveMCP"
    assert bridge["diagnose"]()["native_mcp"] == "found"
    assert bridge["diagnose"]()["resolve"] == "not found"
    installed.side_effect = PermissionError("private-install")
    assert bridge["diagnose"]()["native_mcp"] == "not found"
    assert bridge["diagnose"]()["resolve"] == "not found"


def import_cut(manager, orientation, consent=False):
    sdk = Mock()
    sdk.GetProjectManager.return_value = manager
    return bridge["create"](
        sdk, root, data, orientation, discard_empty_untitled=consent
    )


def refused(manager, reason, consent=True):
    try:
        import_cut(manager, "vertical", consent)
    except bridge["CheckError"] as error:
        assert reason in str(error), error
    else:
        raise AssertionError("Expected refusal")
    manager.CloseProject.assert_not_called()
    manager.SaveProject.assert_not_called()
    manager.LoadProject.assert_not_called()
    manager.DeleteProject.assert_not_called()
    manager.SetCurrentDatabase.assert_not_called()


def placeholder():
    project = Mock()
    project.GetName.return_value = "Untitled Project"
    project.GetUniqueId.return_value = "placeholder"
    project.GetTimelineCount.return_value = 0
    project.GetCurrentTimeline.return_value = None
    project.GetRenderJobList.return_value = []
    project.GetPhotoAlbumCount.return_value = 0
    project.GetCurrentPhotoAlbum.return_value = None
    album = Mock()
    album.GetStills.return_value = []
    project.GetGallery.return_value.GetGalleryStillAlbums.return_value = [album]
    base = project.GetMediaPool.return_value.GetRootFolder.return_value
    base.GetClipList.return_value = []
    base.GetSubFolderList.return_value = []
    return project


def workspace(active=None):
    manager = Mock()
    manager.GetCurrentProject.return_value = active
    manager.GetCurrentDatabase.return_value = {"DbType": "Disk", "DbName": "Test"}
    manager.GetCurrentFolder.return_value = "Root"
    manager.GotoParentFolder.return_value = False
    manager.GotoRootFolder.return_value = True
    manager.GetFolderListInCurrentFolder.return_value = []
    manager.GetProjectListInCurrentFolder.return_value = ["Other"]
    return manager


def preflight_failures():
    active = placeholder()
    manager = workspace(active)
    refused(manager, "lose unsaved changes", consent=False)
    manager.GotoRootFolder.assert_not_called()
    manager.GotoParentFolder.assert_not_called()
    manager.OpenFolder.assert_not_called()
    active.GetMediaPool.assert_not_called()
    manager.CreateProject.assert_not_called()
    for args in ([], ["--diagnose"]):
        result = run_bridge(*args, "--discard-empty-untitled")
        assert result.returncode and "requires --create-new" in result.stderr

    for method, value, reason in (
        ("GetName", "Other", "Close the active project"),
        ("GetName", None, "Close the active project"),
        ("GetUniqueId", " ", "identity"),
        ("GetTimelineCount", 1, "timeline"),
        ("GetTimelineCount", False, "timeline"),
        ("GetCurrentTimeline", Mock(), "timeline"),
        ("GetRenderJobList", [Mock()], "empty project"),
        ("GetRenderJobList", None, "empty project"),
        ("GetPhotoAlbumCount", 1, "photo albums"),
        ("GetCurrentPhotoAlbum", Mock(), "photo albums"),
        ("GetGallery", None, "inspect gallery"),
    ):
        active = placeholder()
        getattr(active, method).return_value = value
        manager = workspace(active)
        refused(manager, reason)
        manager.CreateProject.assert_not_called()
        active.SetSetting.assert_not_called()

    for stills in ([Mock()], None, {}):
        active = placeholder()
        album = Mock()
        album.GetStills.side_effect = [[], stills]
        active.GetGallery.return_value.GetGalleryStillAlbums.return_value.append(album)
        manager = workspace(active)
        refused(manager, "empty gallery")
        manager.CreateProject.assert_not_called()
    active = placeholder()
    active.GetGallery.return_value.GetGalleryStillAlbums.return_value = None
    manager = workspace(active)
    refused(manager, "inspect gallery")
    manager.CreateProject.assert_not_called()

    for method, value, reason in (
        ("GotoRootFolder", False, "library root"),
        ("GetFolderListInCurrentFolder", ["One", " ONE "], "folder list"),
        ("GetFolderListInCurrentFolder", None, "folder list"),
        ("GetFolderListInCurrentFolder", [""], "folder list"),
        ("GetFolderListInCurrentFolder", ["../Work"], "folder list"),
        ("GetCurrentFolder", None, "separate disposable library"),
        ("GetCurrentFolder", " ", "current folder"),
        ("GetCurrentDatabase", {"DbType": "Disk"}, "project library"),
        ("GetCurrentDatabase", None, "project library"),
        ("GotoParentFolder", None, "parent folder"),
    ):
        manager = workspace(placeholder())
        getattr(manager, method).return_value = value
        refused(manager, reason)
        manager.CreateProject.assert_not_called()

    nested = Mock()
    nested.GetClipList.return_value = [Mock()]
    for method, value in (
        ("GetClipList", [Mock()]),
        ("GetClipList", None),
        ("GetSubFolderList", [nested]),
        ("GetSubFolderList", {}),
    ):
        active = placeholder()
        base = active.GetMediaPool.return_value.GetRootFolder.return_value
        getattr(base, method).return_value = value
        manager = workspace(active)
        refused(manager, "empty project")
        manager.CreateProject.assert_not_called()

    with patch("uuid.uuid4") as uuid:
        uuid.return_value.hex = "abcd"
        for names, reason in (
            (["Untitled Project"], "already saved"),
            (["Cinebase-abcd"], "already in use"),
            (None, "project list"),
            ([None], "project list"),
        ):
            manager = workspace(placeholder())
            manager.GetProjectListInCurrentFolder.side_effect = [[], names]
            refused(manager, reason)
            manager.CreateProject.assert_not_called()

    active = placeholder()
    other = placeholder()
    other.GetUniqueId.return_value = "other"
    for states in (
        [None, active],
        [active, None],
        [active, other],
        [active, active, other],
    ):
        manager = workspace()
        manager.GetCurrentProject.side_effect = states
        refused(manager, "Active project changed")
        manager.CreateProject.assert_not_called()
    active.GetRenderJobList.side_effect = [[], [Mock()]]
    manager = workspace(active)
    refused(manager, "empty project")
    manager.CreateProject.assert_not_called()


def creation_failures():
    for uid, reason in (
        (None, "identity"),
        ("placeholder", "Unexpected project identity"),
        ("new", "Active project changed"),
    ):
        manager = workspace(placeholder())
        project = manager.CreateProject.return_value
        project.GetName.side_effect = lambda m=manager: m.CreateProject.call_args.args[
            0
        ]
        project.GetUniqueId.return_value = uid
        refused(manager, reason)
        project.SetSetting.assert_not_called()
    manager = workspace()
    manager.CreateProject.return_value = None
    refused(manager, "Cannot create isolated project")


preflight_failures()
creation_failures()


def setup_import(active=None, plan=data, on_append=None):
    manager = workspace(active)
    project = Mock()
    project.GetUniqueId.return_value = "new"

    def create(name):
        settings.clear()
        project.GetName.return_value = name
        manager.GetCurrentProject.return_value = project
        return project

    manager.CreateProject.side_effect = create
    settings = {}
    project.SetSetting.side_effect = lambda k, v: settings.setdefault(k, v)
    project.GetSetting.side_effect = settings.get
    pool = project.GetMediaPool.return_value
    timeline = pool.CreateEmptyTimeline.return_value
    timeline.GetStartFrame.return_value = 108000
    timeline.GetEndFrame.return_value = 108000 + plan["frames"]
    timeline.GetTrackCount.return_value = 1
    source = Mock()
    source.GetClipProperty.return_value = "160 x 90"
    pool.ImportMedia.return_value = [source]
    clips = []

    def append(requests):
        (request,) = requests
        clip = Mock()
        clip.GetStart.return_value = request["recordFrame"]
        clip.GetDuration.return_value = request["endFrame"] - request["startFrame"]
        clip.GetEnd.return_value = (
            request["recordFrame"] + clip.GetDuration.return_value
        )
        clips.append(clip)
        if on_append:
            on_append(clip, len(clips))
        return [clip]

    pool.AppendToTimeline.side_effect = append
    return manager, project, settings, pool, timeline, source, clips


def isolation_preflight():
    args = ("--create-new", "vertical", "--voice-isolation")
    for value in ("-1", "101", "35.0", "nan", "true"):
        assert "integer from 0 to 100" in run_bridge(*args, value).stderr
    for mode in ([], ["--diagnose"]):
        result = run_bridge(*mode, "--voice-isolation", "35")
        assert "requires --create-new" in result.stderr

    manifest = root / "handoff.json"
    original = manifest.read_bytes()
    sdk = root / "DaVinciResolveScript.py"
    sdk.write_text("raise AssertionError('SDK imported')", encoding="utf-8")
    try:
        for sound in (
            None,
            {},
            {"cleanup": "auto"},
            {"cleanup": {"strength": 35}},
            {"cleanup_lock": "unknown"},
            {"denoise": True},
            {"isolate": True},
            {"isolate": 0},
        ):
            settings = data["sound"] | sound if sound else sound
            manifest.write_text(json.dumps(data | {"sound": settings}), encoding="utf-8")
            result = run_bridge(*args, "35")
            assert result.returncode and "untreated Dialogue" in result.stderr
    finally:
        manifest.write_bytes(original)
        sdk.unlink()


def isolation_trial(
    amount, *, initial=(False, 50), readback=None, fault=None, failure=None, calls="rwr"
):
    manager, project, _, _, timeline, _, clips = setup_import()
    sdk = Mock()
    sdk.scriptapp.return_value.GetProjectManager.return_value = manager
    other = Mock()
    other.GetUniqueId.return_value = "other"
    other.GetTrackName.return_value = "Dialogue"
    timeline.GetUniqueId.return_value = " " if fault == "missing" else "planned"
    timeline.GetTrackName.return_value = "Music" if fault == "track" else "Dialogue"
    project.GetCurrentTimeline.return_value = timeline
    states = {
        timeline: {"isEnabled": initial[0], "amount": initial[1]},
        other: {"isEnabled": False, "amount": 99},
    }
    observed = []

    def switch(stage):
        if fault == "timeline-" + stage:
            project.GetCurrentTimeline.return_value = other
        if fault == "project-" + stage:
            switched = placeholder()
            switched.GetName.return_value = project.GetName.return_value
            switched.GetCurrentTimeline.return_value = timeline
            manager.GetCurrentProject.return_value = switched
        if fault == "rename-" + stage:
            timeline.GetTrackName.return_value = "FX"

    def end():
        switch("before")
        return 108000 + data["frames"]

    # Emulate Resolve reading the active timeline regardless of the receiver.
    def read(track):
        assert track == 1
        observed.append("r")
        state = states[project.GetCurrentTimeline.return_value]
        switch("read" if len(observed) == 1 else "verify")
        if fault == "exception":
            raise RuntimeError("private-media")
        if fault == "invalid":
            return {"isEnabled": 0, "amount": 50}
        if fault == "bad-amount":
            return {"isEnabled": True, "amount": True}
        if len(observed) > 1 and readback is not None:
            return readback
        return state.copy()

    def write(track, state):
        assert track == 1
        observed.append("w")
        assert state == {"isEnabled": bool(amount), "amount": amount or initial[1]}
        if fault == "rejected":
            return False
        if fault == "write-error":
            raise RuntimeError("private-media")
        states[project.GetCurrentTimeline.return_value] = state.copy()
        if fault == "wrong-amount":
            states[timeline]["amount"] = amount + 1
        if fault == "wrong-state":
            states[timeline]["isEnabled"] = False
        switch("write")
        return True

    timeline.GetEndFrame.side_effect = end
    timeline.GetVoiceIsolationState.side_effect = read
    timeline.SetVoiceIsolationState.side_effect = write
    if fault == "unsupported":
        timeline.SetVoiceIsolationState = None
    args = ["resolve.py", "--create-new", "vertical", "--voice-isolation", str(amount)]
    with (
        patch.dict(sys.modules, DaVinciResolveScript=sdk),
        patch.object(sys, "argv", args),
        patch.object(sys, "stdout", new_callable=io.StringIO) as stdout,
        patch.object(sys, "stderr", new_callable=io.StringIO) as stderr,
    ):
        try:
            bridge["main"]()
        except SystemExit as error:
            assert failure and failure in str(error), (fault, error)
            assert "private" not in str(error) and not stdout.getvalue()
            assert "Verified enabled=" not in stderr.getvalue()
            manager.SaveProject.assert_not_called()
        else:
            assert not failure and stdout.getvalue().startswith("Cinebase-")
            actual = readback if readback is not None else states[timeline]
            assert (
                f"Requested enabled={bool(amount)}, amount={amount or initial[1]}. "
                f"Verified enabled={actual['isEnabled']}, amount={actual['amount']}."
            ) in stderr.getvalue()
            manager.SaveProject.assert_called_once()
    assert "".join(observed) == calls, (fault, observed)
    assert states[other] == {"isEnabled": False, "amount": 99}
    for clip in clips:
        clip.GetVoiceIsolationState.assert_not_called()
        clip.SetVoiceIsolationState.assert_not_called()


isolation_preflight()
for strength in (1, 35, 100):
    isolation_trial(strength)
for value in (0, 35):
    isolation_trial(0, initial=(False, value), calls="rr")
    isolation_trial(0, initial=(True, 35), readback={"isEnabled": False, "amount": value})
for invalid in (
    {},
    {"amount": 0},
    {"isEnabled": False},
    {"isEnabled": 0, "amount": 0},
):
    isolation_trial(0, initial=(True, 35), readback=invalid, failure="Invalid Dialogue")
for value in (False, True, 0.0, "0", -1, 101):
    isolation_trial(
        0,
        initial=(True, 35),
        readback={"isEnabled": False, "amount": value},
        failure="Invalid Dialogue",
    )
for enabled, value in ((False, 34), (True, 0), (True, 35)):
    isolation_trial(
        0,
        initial=(True, 35),
        readback={"isEnabled": enabled, "amount": value},
        failure="verification failed",
    )
isolation_trial(0, initial=(True, 35), fault="rejected", failure="rejected", calls="rw")
isolation_trial(
    35, readback={"isEnabled": True, "amount": 0}, failure="verification failed"
)
for stage, expected in (("before", ""), ("read", "r"), ("write", "rw"), ("verify", "rwr")):
    for target, reason in (
        ("timeline", "Active timeline"),
        ("project", "Active project"),
        ("rename", "Dialogue"),
    ):
        isolation_trial(35, fault=f"{target}-{stage}", failure=reason, calls=expected)
        isolation_trial(
            0,
            initial=(True, 35),
            fault=f"{target}-{stage}",
            failure=reason,
            calls=expected,
        )
for problem, reason, expected in (
    ("missing", "timeline identity", ""),
    ("track", "Expected Dialogue", ""),
    ("unsupported", "API unavailable", ""),
    ("exception", "read failed", "r"),
    ("invalid", "Invalid Dialogue", "r"),
    ("bad-amount", "Invalid Dialogue", "r"),
    ("rejected", "rejected", "rw"),
    ("write-error", "write failed", "rw"),
    ("wrong-amount", "verification failed", "rwr"),
    ("wrong-state", "verification failed", "rwr"),
):
    isolation_trial(35, fault=problem, failure=reason, calls=expected)


def library(start, root_name="Root"):
    active = placeholder()
    manager, *_ = setup_import(active)
    projects = {
        (): ["Other"],
        ("Archive",): [],
        ("Archive", "Old"): ["Another film"],
        ("Work",): ["Draft"],
        ("Work", "Today"): [],
    }
    path = start
    moves = []
    destinations = []

    def move(to):
        nonlocal path
        path = to
        moves.append(path)
        return True

    def create(name, original=manager.CreateProject.side_effect):
        destinations.append(path)
        return original(name)

    manager.GetCurrentFolder.side_effect = lambda: path[-1] if path else root_name
    manager.GetFolderListInCurrentFolder.side_effect = lambda: [
        child[-1] for child in projects if child and child[:-1] == path
    ]
    manager.GetProjectListInCurrentFolder.side_effect = lambda: projects[path]
    manager.GotoRootFolder.side_effect = lambda: move(())
    manager.GotoParentFolder.side_effect = lambda: bool(path) and move(path[:-1])
    manager.OpenFolder.side_effect = lambda name: move((*path, name))
    manager.CreateProject.side_effect = create
    return manager, active, projects, moves, destinations


def library_checks():
    nested = ("Work", "Today")
    old = ("Archive", "Old")
    manager, *_ = setup_import(placeholder())
    manager.GetCurrentDatabase.side_effect = AttributeError("private library")
    refused(manager, "separate disposable library")
    manager.CreateProject.assert_not_called()
    manager.GotoRootFolder.assert_not_called()

    # A user-selected empty library with no active project needs no navigation.
    manager, *_ = setup_import()
    manager.GetCurrentDatabase.side_effect = AttributeError("private library")
    manager.GetProjectListInCurrentFolder.return_value = []
    name = import_cut(manager, "vertical")
    manager.CreateProject.assert_called_once_with(name)
    manager.GetCurrentDatabase.assert_not_called()
    manager.GotoParentFolder.assert_not_called()
    manager.GotoRootFolder.assert_not_called()
    manager.OpenFolder.assert_not_called()

    for start, label in (((), "Root"), (nested, "Root"), ((), ""), (nested, "")):
        manager, active, projects, moves, destinations = library(start, label)
        name = import_cut(manager, "vertical", consent=True)
        assert destinations == [start]
        assert moves.count(old) == 2
        expected = [(), ("Work",), nested] if start else [()]
        assert moves[-len(expected) :] == expected
        assert set(moves) == set(projects)
        manager.CreateProject.assert_called_once_with(name)
        manager.LoadProject.assert_not_called()
        manager.CloseProject.assert_not_called()
        manager.DeleteProject.assert_not_called()
        manager.SetCurrentDatabase.assert_not_called()
        active.SetSetting.assert_not_called()

    for value, reason in (
        ([" untitled PROJECT "], "already saved"),
        (["Cinebase-abcd"], "already in use"),
        (None, "project list"),
    ):
        manager, _, projects, moves, destinations = library(nested)
        projects[old] = value
        with patch("uuid.uuid4") as uuid:
            uuid.return_value.hex = "abcd"
            refused(manager, reason)
        assert not destinations and moves[-3:] == [(), ("Work",), nested]

    manager, _, projects, moves, destinations = library(nested)
    projects["Archive", "Today"] = []
    refused(manager, "Ambiguous project folder")
    assert not destinations and moves[-3:] == [(), ("Work",), nested]

    manager, _, projects, moves, destinations = library(("Work", "Work"))
    projects["Work", "Work"] = []
    refused(manager, "Ambiguous project folder")
    assert not destinations and moves == [("Work",), ("Work", "Work")]

    manager, _, _, moves, destinations = library(nested)
    manager.GetFolderListInCurrentFolder.side_effect = list
    refused(manager, "Incomplete folder list. Cannot restore")
    assert not destinations and moves == [("Work",)]
    manager.OpenFolder.assert_not_called()

    manager, _, _, moves, destinations = library(nested)
    current = manager.GetCurrentFolder.side_effect
    manager.GetCurrentFolder.side_effect = lambda: (
        "" if current() == "Work" else current()
    )
    refused(manager, "Cannot identify current folder. Cannot restore")
    assert not destinations and moves == [("Work",), ()]
    manager.OpenFolder.assert_not_called()

    manager, _, _, moves, destinations = library(nested)
    current = manager.GetCurrentFolder.side_effect

    def changed_library():
        if current() == "Work":
            manager.GetCurrentDatabase.return_value["DbName"] = "Changed"
            return ""
        return current()

    manager.GetCurrentFolder.side_effect = changed_library
    refused(manager, "Project library changed. Cannot restore")
    assert not destinations and moves == [("Work",)]
    manager.OpenFolder.assert_not_called()

    manager, _, projects, moves, destinations = library(nested)
    projects[old] = ["Untitled Project"]
    navigate = manager.OpenFolder.side_effect
    manager.OpenFolder.side_effect = lambda child: child != "Today" and navigate(child)
    refused(manager, "already saved. Cannot restore")
    assert not destinations and moves[-1] == ("Work",)

    for fault, reason in (
        ("open", "Cannot open"),
        ("wrong folder", "folder changed"),
        ("exception", "separate disposable library"),
        ("parent", "return to parent"),
        ("restore", "Cannot open"),
        ("projects", "library changed"),
        ("folders", "library changed"),
        ("library", "library changed"),
        ("active", "Active project changed"),
        ("media", "empty project"),
    ):
        check_navigation_failure(fault, reason, nested, old)


def check_navigation_failure(fault, reason, nested, old):
    manager, active, projects, moves, destinations = library(nested)
    open_folder = manager.OpenFolder.side_effect

    def navigate(child):
        if child == "Today" and fault == "restore" and moves.count(nested) == 2:
            return False
        if child == "Old":
            if fault == "open":
                return False
            if fault == "wrong folder":
                return True
            if fault == "exception":
                raise RuntimeError("private folder")
            if fault == "parent":
                manager.GotoParentFolder.side_effect = lambda: False
            if fault == "projects" and old in moves:
                projects[old].append("Changed")
            if fault == "folders":
                projects["Archive", "New"] = []
            if fault == "library":
                manager.GetCurrentDatabase.return_value["DbName"] = "Changed"
            if fault == "active":
                active.GetUniqueId.return_value = "changed"
            if fault == "media":
                active.GetMediaPool().GetRootFolder().GetClipList.return_value = [
                    Mock()
                ]
        return open_folder(child)

    manager.OpenFolder.side_effect = navigate
    refused(manager, reason)
    assert not destinations
    active.SetSetting.assert_not_called()
    if fault in ("library", "active"):
        assert moves[-1] == old
    elif fault == "restore":
        assert moves[-1] == ("Work",)
    else:
        assert moves[-3:] == [(), ("Work",), nested]


library_checks()


def empty_root_checks():
    manager, active, projects, moves, destinations = library((), "")
    projects.clear()
    projects[()] = []
    refused(manager, "lose unsaved changes", consent=False)
    manager.GetCurrentFolder.assert_not_called()
    manager.GotoParentFolder.assert_not_called()
    manager.GotoRootFolder.assert_not_called()
    active.GetMediaPool.assert_not_called()
    name = import_cut(manager, "vertical", consent=True)
    assert destinations == [()] and moves == [(), ()]
    manager.CreateProject.assert_called_once_with(name)
    manager.GotoParentFolder.assert_called_once_with()
    manager.OpenFolder.assert_not_called()

    for method, value, reason in (
        ("GotoParentFolder", True, "Cannot identify current folder"),
        ("GotoParentFolder", 0, "parent folder"),
        ("GotoParentFolder", None, "parent folder"),
        ("GotoRootFolder", 1, "library root"),
        ("GotoRootFolder", False, "library root"),
        ("GotoRootFolder", None, "library root"),
        ("GetFolderListInCurrentFolder", [""], "folder list"),
        ("GetCurrentDatabase", {"DbType": "Cloud", "DbName": "Test"}, "current folder"),
    ):
        manager = workspace(placeholder())
        manager.GetCurrentFolder.return_value = ""
        getattr(manager, method).return_value = value
        refused(manager, reason)
        manager.CreateProject.assert_not_called()
        manager.OpenFolder.assert_not_called()

    for motion in ("GotoParentFolder", "GotoRootFolder"):
        for fault, reason in (
            ("folder", "folder changed"),
            ("projects", "library changed"),
            ("children", "library changed"),
            ("database", "library changed"),
            ("uid", "Active project changed"),
        ):
            active = placeholder()
            manager = workspace(active)
            manager.GetCurrentFolder.return_value = ""

            def change(fault=fault, manager=manager, active=active, motion=motion):
                if fault == "folder":
                    manager.GetCurrentFolder.return_value = "Root"
                elif fault == "projects":
                    manager.GetProjectListInCurrentFolder.return_value.append("New")
                elif fault == "children":
                    manager.GetFolderListInCurrentFolder.return_value.append("New")
                elif fault == "database":
                    manager.GetCurrentDatabase.return_value["DbName"] = "Other"
                else:
                    active.GetUniqueId.return_value = "changed"
                return motion == "GotoRootFolder"

            getattr(manager, motion).side_effect = change
            refused(manager, reason)
            manager.CreateProject.assert_not_called()
            manager.OpenFolder.assert_not_called()
            if motion == "GotoParentFolder":
                manager.GotoRootFolder.assert_not_called()

    nested = ("Work", "Today")
    for unreadable in (None, "  "):
        manager, _, _, moves, destinations = library(nested, "")
        current = manager.GetCurrentFolder.side_effect
        manager.GetCurrentFolder.side_effect = lambda read=current, bad=unreadable: (
            bad if read() == "Work" else read()
        )
        refused(manager, "Cannot identify current folder")
        assert not destinations and moves == [("Work",), nested]

    for location in ((), ("Archive", "Old")):
        manager, _, projects, moves, destinations = library(nested, "")
        projects[location] = ["Untitled Project"]
        refused(manager, "already saved")
        assert not destinations and moves[-3:] == [(), ("Work",), nested]

    manager, _, _, moves, destinations = library(nested, "")
    current = manager.GetCurrentFolder.side_effect
    manager.GetCurrentFolder.side_effect = lambda: (
        "" if current() == "Old" else current()
    )
    refused(manager, "folder changed")
    assert not destinations and moves[-3:] == [(), ("Work",), nested]

    manager, _, _, moves, destinations = library(nested, "")
    current = manager.GetCurrentFolder.side_effect
    manager.GetCurrentFolder.side_effect = lambda: (
        "" if current() == "Today" and moves.count(nested) == 3 else current()
    )
    refused(manager, "folder changed. Cannot restore")
    assert not destinations and moves[-3:] == [(), ("Work",), nested]

    manager, _, _, moves, destinations = library(("Work",), "")
    manager.GotoRootFolder.side_effect = lambda: False
    refused(manager, "Cannot verify library root. Cannot restore")
    assert not destinations and moves == [()]
    manager.OpenFolder.assert_not_called()


empty_root_checks()


def changed_root_projects(label, change_at):
    nested = ("Work", "Today")
    manager, _, _, moves, destinations = library(nested, label)
    projects = manager.GetProjectListInCurrentFolder.side_effect
    reads = 0

    def listing():
        nonlocal reads
        if moves and moves[-1] == ():
            reads += 1
            if reads >= change_at:
                return [*projects(), "Saved meanwhile"]
        return projects()

    manager.GetProjectListInCurrentFolder.side_effect = listing
    refused(manager, "Project library changed")
    assert not destinations and moves[-3:] == [(), ("Work",), nested]


for root_label in ("Root", ""):
    for changed_read in (2, 3, 5, 8):
        changed_root_projects(root_label, changed_read)


def exercise(orientation):
    active = placeholder() if orientation == "landscape" else None
    manager, project, settings, pool, timeline, source, clips = setup_import(active)
    sdk = Mock()
    sdk.scriptapp.return_value.GetProjectManager.return_value = manager
    args = ["resolve.py", "--create-new", orientation]
    if active:
        args.append("--discard-empty-untitled")
    with (
        patch.dict(sys.modules, DaVinciResolveScript=sdk),
        patch.object(sys, "argv", args),
        patch.object(sys, "stdout", new_callable=io.StringIO) as stdout,
    ):
        bridge["main"]()
    name = stdout.getvalue().strip()
    assert name.startswith("Cinebase-")
    manager.CreateProject.assert_called_once_with(name)
    manager.CloseProject.assert_not_called()
    if active:
        active.SetSetting.assert_not_called()
        manager.GotoRootFolder.assert_called()
    else:
        manager.GotoRootFolder.assert_not_called()
    assert settings["timelineFrameRate"] == "30"
    assert int(settings["timelineResolutionWidth"]) == data["formats"][orientation][0]
    assert len(clips) == 7
    timeline.GetVoiceIsolationState.assert_not_called()
    timeline.SetVoiceIsolationState.assert_not_called()
    for clip in clips:
        clip.SetEnd.assert_not_called()
    assert clips[0].SetCDL.call_args.args[0]["Slope"] == "2.0 2.0 2.0"
    assert clips[1].SetProperty.call_args == call("Scaling", 2)
    source.LinkProxyMedia.assert_called_once_with(str(root.resolve() / "proxy-1.mp4"))
    duration = data["frames"] - 60
    assert timeline.AddMarker.call_args_list[1].args[0] == duration
    assert timeline.AddMarker.call_args_list[2].args[0] == duration + 30
    assert clips[2].GetStart() == 108000 + duration + 30
    assert clips[2].GetDuration() == 30
    request = pool.AppendToTimeline.call_args_list[0].args[0][0]
    assert request["startFrame"] == (0 if data["shots"][0]["shot"].get("speed") else 15)
    assert request["endFrame"] - request["startFrame"] == duration
    assert timeline.AddTrack.call_count == 3
    assert timeline.SetTrackName.call_args_list[-1] == call("audio", 4, "Music")
    manager.SaveProject.assert_called_once()
    manager.LoadProject.assert_not_called()
    if orientation == "vertical":
        assert clips[0].SetProperty.call_args_list[1].args[1] < 0

    for changed in ("name", "uid"):
        switched = Mock()
        if changed == "name":
            switched.GetName.return_value = "Renamed"
        else:
            switched.GetName.side_effect = project.GetName
        switched.GetUniqueId.return_value = "new" if changed == "name" else "other"
        manager.GetCurrentProject.side_effect = [None, None, None, project, switched]
        project.SetSetting.reset_mock()
        manager.SaveProject.reset_mock()
        refused(manager, "Active project changed")
        project.SetSetting.assert_called_once()

    manager.GetCurrentProject.side_effect = None
    manager.GetCurrentProject.return_value = None

    def switch_before_save():
        manager.GetCurrentProject.return_value = placeholder()
        return 108000 + data["frames"]

    timeline.GetEndFrame.side_effect = switch_before_save
    refused(manager, "Active project changed")


for orientation in ("vertical", "landscape"):
    exercise(orientation)

manager, _, _, pool, _, source, _ = setup_import()
source.LinkProxyMedia.return_value = False
refused(manager, "rejected proxy link")
pool.CreateEmptyTimeline.assert_not_called()


def set_duration(clip, frames):
    clip.GetDuration.return_value = frames
    clip.GetEnd.return_value = clip.GetStart.return_value + frames


def consecutive_photos():
    photo, video = data["shots"][1:]
    plan = dict(
        data,
        frames=135,
        shots=[
            dict(photo, at=0, shot=dict(photo["shot"], frames=45)),
            dict(photo, at=45, shot=dict(photo["shot"], frames=60)),
            dict(video, at=105),
        ],
    )

    def append(clip, number):
        if number in (2, 3):
            assert clips[-2].GetEnd() == clip.GetStart()
            assert clips[-2].GetDuration() == (45 if number == 2 else 60)
        if number <= 2:
            set_duration(clip, 150)

            def trim(end):
                set_duration(clip, end - clip.GetStart())
                return True

            clip.SetEnd.side_effect = trim

    manager, _, _, pool, timeline, _, clips = setup_import(plan=plan, on_append=append)
    resolve = Mock()
    resolve.GetProjectManager.return_value = manager
    bridge["create"](resolve, root, plan, "vertical")
    clips[0].SetEnd.assert_called_once_with(108045)
    clips[1].SetEnd.assert_called_once_with(108105)
    for clip in clips[2:]:
        clip.SetEnd.assert_not_called()
    assert clips[2].GetEnd() == 108135
    assert pool.AppendToTimeline.call_args_list[2].args[0][0]["startFrame"] == 31.5
    assert [marker.args[0] for marker in timeline.AddMarker.call_args_list] == [
        0,
        45,
        105,
    ]
    assert all(clip.GetDuration() == 135 for clip in clips[3:])
    manager.SaveProject.assert_called_once()


def timing_failures():
    def append(clip, number):
        if number == 1 and fault == "video":
            set_duration(clip, 150)
        if number == 3 and fault == "adjacent":
            set_duration(clips[1], 29)
        if number != 2 or fault in ("adjacent", "timeline"):
            return
        set_duration(clip, 150)
        if fault == "unsupported":
            del clip.SetEnd
        elif fault == "rejected":
            clip.SetEnd.return_value = False
        elif fault == "exception":
            clip.SetEnd.side_effect = RuntimeError("private path")
        elif fault == "unchanged":
            clip.SetEnd.return_value = True
        elif fault == "shifted":
            clip.GetStart.return_value += 1
        elif fault == "switched":
            manager.GetCurrentProject.return_value = placeholder()
        else:

            def trim(end):
                set_duration(clip, 30)
                if fault == "unreadable":
                    clip.GetEnd.return_value = None
                elif fault == "off by one":
                    clip.GetEnd.return_value = end - 1
                else:
                    clip.GetStart.return_value += 1
                return True

            clip.SetEnd.side_effect = trim

    for fault, reason, count in (
        ("video", "duration mismatch", 1),
        ("unsupported", "SetEnd", 2),
        ("rejected", "SetEnd", 2),
        ("exception", "SetEnd", 2),
        ("unchanged", "duration mismatch", 2),
        ("shifted", "start mismatch", 2),
        ("switched", "Active project changed", 2),
        ("unreadable", "GetEnd", 2),
        ("off by one", "Inconsistent clip timing", 2),
        ("moved", "start mismatch", 2),
        ("adjacent", "duration mismatch", 7),
        ("timeline", "Timeline drift", 7),
    ):
        manager, _, _, _, timeline, _, clips = setup_import(on_append=append)
        if fault == "timeline":
            timeline.GetEndFrame.return_value += 1
        refused(manager, reason)
        assert len(clips) == count
        if fault in ("video", "shifted", "switched"):
            clips[-1].SetEnd.assert_not_called()


consecutive_photos()
timing_failures()


def lut_checks(lut_root):
    content = b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n"
    digest = hashlib.sha256(content).hexdigest()
    relative = f"Cinebase/{digest}.cube"
    target = lut_root / relative
    plan = deepcopy(data)
    manifest = root / "handoff.json"
    original = manifest.read_bytes()
    for i in (0, 2):
        cube = f"grade-{i}.cube"
        (root / cube).write_bytes(content)
        plan["sha256"][cube] = digest
        entry = plan["shots"][i]
        entry["lut"] = cube
        entry["shot"]["look"] = {"lut": {"name": "sample", "sha256": digest}}
    try:
        manifest.write_text(json.dumps(plan), encoding="utf-8")
        assert bridge["check"](root) == plan
        assert run_bridge("--install-luts").returncode
        assert run_bridge("--create-new", "vertical", "--install-luts").returncode
        inventory = ("--create-new", "vertical", "--lut-root", str(lut_root))
        for args in (
            ("--lut-inventory-complete",),
            ("--lut-master", "a", "--lut-master", "b"),
        ):
            assert "exactly one --lut-master" in run_bridge(*inventory, *args).stderr
        assert run_bridge("--diagnose", "--lut-root", str(lut_root)).returncode
        for invalid in ("../private.cube", str(target), "grade-2.cube", None):
            bad = deepcopy(plan)
            bad["shots"][0]["lut"] = invalid
            manifest.write_text(json.dumps(bad), encoding="utf-8")
            assert "Bad packaged LUT identity" in run_bridge().stderr
        bad = deepcopy(plan)
        bad["shots"][0]["shot"]["look"]["lut"]["sha256"] = "0" * 64
        manifest.write_text(json.dumps(bad), encoding="utf-8")
        assert "Bad packaged LUT identity" in run_bridge().stderr
        assert not target.parent.exists()
    finally:
        manifest.write_bytes(original)

    master = lut_root / "master"
    master.mkdir(mode=0o700)
    conflict = master / relative
    conflict.parent.mkdir(mode=0o700)

    def run(*, directory=lut_root, install=False, locations=None, fault=None, stop=None):
        def append(clip, number):
            if number not in (1, 3):
                return
            node = clip.GetNodeGraph.return_value
            node.GetLUT.return_value = "other.cube" if fault == "busy" else ""

            def assign(index, path):
                assert index == 1 and path == str(target)
                assert target.read_bytes() == content
                assert project.RefreshLUTList.called
                clip.SetCDL.assert_not_called()
                if fault == "exception":
                    raise RuntimeError("private-path")
                if fault == "switch":
                    manager.GetCurrentProject.return_value = placeholder()
                if fault == "selected":
                    conflict.write_bytes(content)
                if fault == "volume-after-write":
                    volume_flags.return_value = 0x201000
                node.GetLUT.return_value = (
                    str(target) if fault == "absolute" else relative
                )
                if fault == "wrong":
                    node.GetLUT.return_value = f"Other/{target.name}"
                return fault != "rejected"

            def cdl(grade):
                node.SetLUT.assert_called_once_with(1, str(target))
                assert node.method_calls[-1] == call.GetLUT(1)
                assert grade["NodeIndex"] == "1"
                if fault == "late":
                    node.GetLUT.return_value = ""
                if fault == "later-root" and number == 3:
                    conflict.write_bytes(content)
                if fault == "volume-before-save" and number == 3:
                    volume_flags.return_value = 0
                return True

            node.SetLUT.side_effect = assign
            clip.SetCDL.side_effect = cdl

        manager, project, _, _, timeline, _, clips = setup_import(
            plan=plan, on_append=append
        )
        project.RefreshLUTList.return_value = fault != "refresh"
        if fault == "unsupported":
            project.RefreshLUTList = None
        sdk = Mock()
        sdk.GetProjectManager.return_value = manager
        if fault == "refresh-duplicate":
            def duplicate():
                conflict.write_bytes(content)
                return True

            project.RefreshLUTList.side_effect = duplicate
        if locations is None:
            locations = (master, directory)
        with patch.object(sys, "stderr", new_callable=io.StringIO) as stderr:
            try:
                bridge["create"](
                    sdk,
                    root,
                    plan,
                    "vertical",
                    lut_root=directory,
                    install_luts=install,
                    lut_locations=locations,
                )
            except bridge["CheckError"] as error:
                assert (
                    stop and stop in str(error) and "private-path" not in str(error)
                ), error
                manager.SaveProject.assert_not_called()
                assert "Verified LUT before CDL" not in stderr.getvalue()
                if fault not in ("late", "later-root", "volume-before-save"):
                    clips[0].SetCDL.assert_not_called()
                return
        assert not stop
        manager.SaveProject.assert_called_once()
        clips[1].GetNodeGraph.assert_not_called()
        clips[1].SetCDL.assert_not_called()
        report = stderr.getvalue()
        assert str(lut_root) not in report
        if "CDL skipped" in report:
            assert report.count("CDL skipped") == 2
            assert report.count("trusted --lut-root") == 2
            assert "Verified LUT before CDL" not in report
        else:
            assert "operator-attested" in report
        assert "Apply grade-" not in timeline.AddMarker.call_args_list[1].args[3]
        for i in (0, 2):
            note = timeline.AddMarker.call_args_list[i].args[3]
            if "CDL skipped" in report:
                clips[i].SetCDL.assert_not_called()
                clips[i].GetNodeGraph.return_value.SetLUT.assert_not_called()
                assert f"Apply grade-{i}.cube then CDL manually" in note
            else:
                clips[i].SetCDL.assert_called_once()
                assert "Apply grade-" not in note
                project.RefreshLUTList.assert_called_once_with()
        return report

    assert "no --lut-root" in run(directory=None)
    shared = lut_root / "shared"
    (shared / "Cinebase").mkdir(parents=True, mode=0o700)
    shared.chmod(0o777)
    shadow = shared / relative
    shadow.write_bytes(content)
    shadow.chmod(0o644)
    second = content.replace(b"1 1 1", b"1 1 0.9")
    second_digest = hashlib.sha256(second).hexdigest()
    second_shadow = shadow.with_name(second_digest + ".cube")
    second_shadow.write_bytes(second)
    second_shadow.chmod(0o644)
    shared_files = (shared, shadow.parent, shadow, second_shadow)
    before = [p.stat() for p in shared_files]
    plan["sha256"]["grade-2.cube"] = second_digest
    plan["shots"][2]["shot"]["look"]["lut"]["sha256"] = second_digest
    (root / "grade-2.cube").write_bytes(second)
    for consent in (False, True):
        report = run(directory=shared, install=consent, locations=(shared,))
        assert report.count("Unsafe LUT root") == 2
        assert report.count("then CDL manually") == 2
    assert [p.stat() for p in shared_files] == before
    assert shadow.read_bytes() == content
    assert second_shadow.read_bytes() == second
    plan["sha256"]["grade-2.cube"] = digest
    plan["shots"][2]["shot"]["look"]["lut"]["sha256"] = digest
    (root / "grade-2.cube").write_bytes(content)
    nested = shared / "private"
    nested.mkdir(mode=0o700)
    assert "Unsafe LUT root ancestor" in run(directory=nested, install=True)
    assert not list(nested.iterdir())
    assert "missing" in run()
    assert "already graded" in run(install=True, fault="busy")
    assert "Unsafe" in run(directory=Path("relative"), install=True)
    lut_root.chmod(0o775)
    assert "Unsafe LUT root" in run(install=True)
    lut_root.chmod(0o700)
    assert not target.parent.exists()
    outside = lut_root / "outside"
    outside.mkdir(mode=0o700)
    target.parent.symlink_to(outside)
    assert "CDL skipped" in run(install=True)
    assert not list(outside.iterdir())
    target.parent.unlink()
    open_fd = os.fdopen

    def interrupt_write(fd, mode):
        stream = open_fd(fd, mode)
        if mode == "wb":
            with stream:
                stream.write(content[:10])
            raise OSError("interrupted write")
        return stream

    with patch("os.fdopen", side_effect=interrupt_write):
        assert "CDL skipped" in run(install=True)
    assert not list(target.parent.iterdir())

    def concurrent_install(directory, staging, name):
        target.write_bytes(b"concurrent")
        return bridge["publish_cube"](directory, staging, name)

    with patch.dict(bridge["prepare_lut"].__globals__, publish_cube=concurrent_install):
        assert "CDL skipped" in run(install=True)
    assert target.read_bytes() == b"concurrent"
    assert list(target.parent.iterdir()) == [target]
    target.unlink()
    for locations, reason in (
        ((), "Missing complete LUT inventory"),
        ((master,), "absent from active locations"),
        ((shared, lut_root), "Unsafe LUT root"),
        ((lut_root, shared), "Unsafe LUT root"),
        ((master, lut_root, master), "Duplicate LUT location"),
        ((master, lut_root / "missing", lut_root), "inaccessible"),
    ):
        assert reason in run(install=True, locations=locations)
        assert not target.exists()
    assert shadow.read_bytes() == content
    inaccessible = lut_root / "unreadable"
    inaccessible.mkdir(mode=0o700)
    if os.getuid() != 0:
        inaccessible.chmod(0)
        try:
            assert "inaccessible" in run(locations=(master, inaccessible, lut_root))
        finally:
            inaccessible.chmod(0o700)
    assert not target.exists()
    conflict.write_bytes(content)
    assert "Ambiguous" in run(install=True)
    assert not target.exists()
    conflict.unlink()
    conflict.symlink_to(target)
    assert "Ambiguous" in run(install=True)
    conflict.unlink()
    assert "Ambiguous" in run(install=True, fault="refresh-duplicate")
    assert target.read_bytes() == content
    conflict.unlink()
    assert "refresh unavailable" in run(fault="unsupported")
    for fault in ("selected", "later-root"):
        run(fault=fault, stop="Cannot verify")
        conflict.unlink()
    if sys.platform == "darwin":
        volume_flags = Mock(return_value=0x1000)
        with patch.dict(
            bridge["check_lut_access"].__globals__, darwin_volume_flags=volume_flags
        ):
            assert "Verified LUT before CDL on 2" in run()
            for flags in (0, 0x201000):
                volume_flags.return_value = flags
                assert "local volume enforcing ownership" in run(install=True)
            for fault in ("volume-after-write", "volume-before-save"):
                volume_flags.return_value = 0x1000
                run(fault=fault, stop="Cannot verify")

        # Fail closed when the volume lookup itself fails.
        with patch("ctypes.CDLL") as libc:
            libc.return_value.fstatfs.return_value = -1
            getattr(libc.return_value, "fstatfs$INODE64").return_value = -1
            assert "Cannot verify LUT volume ownership" in run()

        ancestor = lut_root / "acl-parent"
        ancestor.mkdir(mode=0o700)
        grant = "everyone allow add_file,add_subdirectory,delete_child,file_inherit,directory_inherit"
        subprocess.run(["chmod", "+a", grant, ancestor], check=True)
        inherited = ancestor / "inherited"
        inherited.mkdir(mode=0o700)
        assert "Unsafe LUT ACL" in run(directory=inherited, install=True, locations=(inherited,))
        assert not (inherited / "Cinebase").exists()
        for path in (master, target.parent, target):
            grant = "everyone allow write" if path == target else "everyone allow add_file,delete_child"
            subprocess.run(["chmod", "+a", grant, path], check=True)
            try:
                assert "Unsafe LUT ACL" in run()
            finally:
                subprocess.run(["chmod", "-a", grant, path], check=True)
    target.unlink()
    assert "Verified LUT before CDL on 2" in run(install=True)
    assert "Verified LUT before CDL on 2" in run()
    target.unlink()
    interrupted = subprocess.run(
        [
            sys.executable,
            "-I",
            "-B",
            "-c",
            """
import os, runpy, sys
from pathlib import Path

bridge = runpy.run_path(sys.argv[1])
prepare = bridge["prepare_lut"]
publish = bridge["publish_cube"]

def interrupt(*args):
    publish(*args)
    os._exit(42)

prepare.__globals__["publish_cube"] = interrupt
prepare(Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
""",
            root / "resolve.py",
            lut_root,
            digest,
            root / "grade-0.cube",
        ],
        check=False,
    )
    assert interrupted.returncode == 42
    assert target.stat().st_nlink == 1 and target.read_bytes() == content
    assert target.parent.stat().st_mode & 0o777 == 0o700
    assert list(target.parent.iterdir()) == [target]
    stamp = target.stat().st_mtime_ns
    assert "Verified LUT before CDL on 2" in run()
    assert "Verified LUT before CDL on 2" in run(install=True)
    assert target.stat().st_mtime_ns == stamp
    target.chmod(0o620)
    assert "Unsafe LUT file" in run(install=True)
    target.chmod(0o600)
    alias = outside / "alias.cube"
    os.link(target, alias)
    assert "Unsafe LUT file" in run()
    alias.unlink()
    assert "refresh rejected" in run(fault="refresh")
    for fault, reason in (
        ("wrong", "Cannot verify"),
        ("absolute", "Cannot verify"),
        ("exception", "SetLUT failed"),
        ("rejected", "SetLUT rejected"),
        ("switch", "Active project changed"),
        ("late", "Cannot verify"),
    ):
        run(fault=fault, stop=reason)
    target.write_bytes(b"collision")
    assert "content mismatch" in run(install=True)
    assert target.read_bytes() == b"collision"
    target.unlink()
    target.symlink_to(root / "grade-0.cube")
    assert "CDL skipped" in run(install=True)
    assert target.is_symlink()
    target.parent.chmod(0o755)
    assert "Unsafe Cinebase" in run(install=True)
    assert target.parent.stat().st_mode & 0o777 == 0o755


with TemporaryDirectory(dir=root) as temporary:
    lut_checks(Path(temporary).resolve())
