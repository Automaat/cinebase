"""Exercise the generated bridge with synthetic media and an in-memory SDK."""

import runpy
import sys
from pathlib import Path
from unittest.mock import Mock, call

root = Path(sys.argv[1])
bridge = runpy.run_path(str(root / "resolve.py"))
data = bridge["check"](root)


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
    assert len(clips) == 6
    assert clips[0].SetCDL.call_args.args[0]["Slope"] == "2.0 2.0 2.0"
    assert clips[1].SetProperty.call_args == call("Scaling", 2)
    assert source.LinkProxyMedia.call_count == 1
    duration = data["frames"] - 30
    assert timeline.AddMarker.call_args_list[1].args[0] == duration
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
