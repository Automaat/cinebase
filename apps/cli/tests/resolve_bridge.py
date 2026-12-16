"""Exercise the generated bridge with synthetic media and an in-memory SDK."""

import hashlib
import json
import runpy
import subprocess
import sys
import wave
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
        result = run_bridge("--diagnose")
        result.check_returncode()
        report = json.loads(result.stdout)
        assert report["scripting_module"] == "found"
        assert report["live_connection"] == "unverified"
        assert not result.stderr and str(root) not in result.stdout
        with TemporaryDirectory(dir=root) as directory:
            blocked = Path(directory)
            blocked.chmod(0)
            try:
                with patch.object(sys, "path", [directory, str(root)]):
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
    }
    installed.side_effect = lambda path: path.name == "ResolveMCP"
    assert bridge["diagnose"]()["native_mcp"] == "found"
    assert bridge["diagnose"]()["resolve"] == "not found"
    installed.side_effect = PermissionError("private-install")
    assert bridge["diagnose"]()["native_mcp"] == "not found"
    assert bridge["diagnose"]()["resolve"] == "not found"


def import_cut(manager, orientation):
    sdk = Mock()
    sdk.GetProjectManager.return_value = manager
    return bridge["create"](sdk, root, data, orientation)


def refused(manager, reason):
    try:
        import_cut(manager, "vertical")
    except RuntimeError as error:
        assert reason in str(error)
        return
    raise AssertionError("Expected refusal")


active = Mock()
refused(active, "Close the active project")
active.CreateProject.assert_not_called()
active.SaveProject.assert_not_called()


def exercise(orientation):
    manager = Mock()
    project = Mock()
    manager.GetCurrentProject.return_value = None

    def create(name):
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
    timeline.GetEndFrame.return_value = 108000 + data["frames"]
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
        clips.append(clip)
        return [clip]

    pool.AppendToTimeline.side_effect = append
    assert import_cut(manager, orientation).startswith("Cinebase-")
    assert settings["timelineFrameRate"] == "30"
    assert int(settings["timelineResolutionWidth"]) == data["formats"][orientation][0]
    assert len(clips) == 7
    assert clips[0].SetCDL.call_args.args[0]["Slope"] == "2.0 2.0 2.0"
    assert clips[1].SetProperty.call_args == call("Scaling", 2)
    assert source.LinkProxyMedia.call_count == 1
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

    manager.GetCurrentProject.side_effect = [None, Mock()]
    project.SetSetting.reset_mock()
    manager.SaveProject.reset_mock()
    refused(manager, "Active project changed")
    project.SetSetting.assert_not_called()
    manager.SaveProject.assert_not_called()


for orientation in ("vertical", "landscape"):
    exercise(orientation)
