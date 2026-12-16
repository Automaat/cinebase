"""Exercise an offline render and Resolve handoff using a synthetic blue plate."""

import json
import os
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from unittest.mock import Mock, call


def run(*args, **kwargs):
    return subprocess.check_output(args, **kwargs)


def pixel(movie, x, y, alpha=False):
    mode = "alphaextract,format=gray" if alpha else "format=rgb24"
    return run(
        "ffmpeg",
        "-v",
        "error",
        "-i",
        movie,
        "-vf",
        f"{mode},crop=1:1:{x}:{y}",
        "-f",
        "rawvideo",
        "-",
    )


def check_bridge(output, orientation):
    bridge = runpy.run_path(str(output / "resolve.py"))
    data = bridge["check"](output)
    manager = Mock()
    project = Mock()
    manager.GetCurrentProject.return_value = None

    def create(name):
        project.GetName.return_value = name
        manager.GetCurrentProject.return_value = project
        return project

    manager.CreateProject.side_effect = create
    settings = {}
    project.SetSetting.side_effect = lambda key, value: settings.setdefault(key, value)
    project.GetSetting.side_effect = settings.get
    pool = project.GetMediaPool.return_value
    timeline = pool.CreateEmptyTimeline.return_value
    timeline.GetStartFrame.return_value = 100
    timeline.GetEndFrame.return_value = 106
    timeline.GetTrackCount.return_value = 1

    def ingest(paths):
        source = Mock()
        (source.path,) = paths
        source.GetClipProperty.return_value = "160 x 90"
        return [source]

    def append(requests):
        (request,) = requests
        clip = Mock()
        clip.GetStart.return_value = request["recordFrame"]
        clip.GetDuration.return_value = request["endFrame"] - request["startFrame"]
        return [clip]

    pool.ImportMedia.side_effect = ingest
    pool.AppendToTimeline.side_effect = append
    resolve = Mock()
    resolve.GetProjectManager.return_value = manager
    bridge["create"](resolve, output, data, orientation)
    assert call("video") in timeline.AddTrack.call_args_list
    videos = [
        item.args[0][0]
        for item in pool.AppendToTimeline.call_args_list
        if item.args[0][0]["mediaType"] == 1
    ]
    base, overlay = videos
    assert base["trackIndex"] == 1 and base["mediaPoolItem"].path.endswith("plate.mp4")
    assert overlay["trackIndex"] == 2 and overlay["recordFrame"] == 101
    assert overlay["startFrame"] == 0 and overlay["endFrame"] == 3
    assert overlay["mediaPoolItem"].path == str(
        output / f"remotion-{orientation}-4k.mov"
    )


def check_interrupt(render, tools, root, offline):
    node = tools / "node"
    node.write_text(
        "#!/bin/sh\n"
        "trap 'echo closed > \"$CONTROL/closed\"; exit 0' TERM\n"
        'echo ready > "$CONTROL/ready"\n'
        "/bin/sleep 15\n"
    )
    node.chmod(0o700)
    with subprocess.Popen(
        render,
        env={**offline, "CONTROL": str(root)},
        start_new_session=True,
        stderr=subprocess.PIPE,
    ) as process:
        for _ in range(100):
            if (root / "ready").exists() or process.poll() is not None:
                break
            time.sleep(0.05)
        assert (root / "ready").exists()
        os.killpg(process.pid, signal.SIGINT)
        _, error = process.communicate(timeout=10)
        assert process.returncode and b"interrupted" in error
    assert (root / "closed").exists() and not list(root.glob(".tmp*"))
    node.unlink()


def exercise(root):
    cli = [Path(sys.argv[1]).resolve(), "--db", root / "catalog.sqlite"]
    card = root / "card"
    card.mkdir()
    run(
        "ffmpeg",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=blue:s=160x90:r=30:d=1",
        "-c:v",
        "mpeg4",
        card / "plate.mp4",
    )
    run(*cli, "scan", "demo", card, "--probe")
    run(*cli, "analyze", card, "1")
    shutil.copyfile(card / "plate.mp4", root / "1.mp4")
    plan = root / "plan.json"
    plan.write_text(
        json.dumps(
            {
                "version": 1,
                "name": "Test",
                "shots": [{"asset": 1, "start_ms": 0, "frames": 6}],
            }
        )
    )
    cut = root / "cut"
    design = root / "design.json"
    spec = {"composition": "Progress", "color": "white", "start": 1, "end": 4}
    render = [*cli, "render", plan, root, cut, "--remotion", design]
    tools = root / "tools"
    tools.mkdir()
    for tool in ("ffmpeg", "ffprobe"):
        (tools / tool).symlink_to(shutil.which(tool))
    offline = {**os.environ, "PATH": str(tools)}
    for change in (
        {"composition": "other"},
        {"url": "https://example.invalid"},
        {"end": 7},
        {"end": 1},
        {"start": -1},
        {},
    ):
        design.write_text(json.dumps({**spec, **change}))
        result = subprocess.run(render, check=False, env=offline, capture_output=True)
        assert result.returncode and not cut.exists()
        assert (b"remotion-setup" in result.stderr) == (not change), result.stderr
    run(*cli, "render", plan, root, root / "plain", env=offline)
    check_interrupt(render, tools, root, offline)
    run(*render)
    edit = json.loads(run(*cli, "edit-plan", root, "--cut", cut))
    assert edit["overlays"][0]["design"] == spec and edit["schedule"]["frames"] == 6
    assert edit["overlays"][0]["kind"] == "remotion"
    assert subprocess.run(
        [*cli, "render", cut / "edit.json", root, root / "twice"],
        check=False,
        capture_output=True,
    ).returncode
    output = root / "resolve"
    export = [*cli, "resolve", cut, root, output, "--source", f"demo={card}"]
    run(*export, env=offline)
    run(sys.executable, output / "resolve.py")
    for orientation in ("vertical", "landscape"):
        width, height = edit["dimensions"][orientation]
        x, y = width // 5, round(height * 0.087)
        rgb = pixel(cut / f"{orientation}.mp4", x, y)
        assert [r > 180 for r in rgb[::3]] == [False, True, True, True, False, False], (
            rgb
        )
        assert all(b > 180 for b in rgb[2::3])
        assert max(pixel(cut / orientation / "000.mp4", x, y)[::3]) < 60
        for directory, target in [(cut, "preview"), (output, "4k")]:
            mov = directory / f"remotion-{orientation}-{target}.mov"
            doc = json.loads((directory / f"{orientation}.otio").read_text())
            base, layer = doc["tracks"]["children"][:2]
            assert base["kind"] == layer["kind"] == "Video"
            gap, clip = layer["children"]
            assert gap["source_range"]["duration"]["value"] == 1
            assert (
                clip["name"] == mov.name
                and clip["source_range"]["duration"]["value"] == 3
            )
            if target == "4k":
                width, height = doc["metadata"]["size"]
            y = round(height * 0.087)
            assert pixel(mov, width // 5, y, True) == bytes([255] * 3)
            assert pixel(mov, width * 4 // 5, y, True) == bytes([0, 0, 255])
        check_bridge(output, orientation)
    mov.write_bytes(b"changed")
    assert subprocess.run(
        [sys.executable, output / "resolve.py"], check=False, capture_output=True
    ).returncode
    (cut / mov.name).unlink()
    export[6] = root / "bad"
    assert (
        subprocess.run(export, check=False, capture_output=True).returncode
        and not (root / "bad").exists()
    )


with tempfile.TemporaryDirectory() as temp:
    exercise(Path(temp))
