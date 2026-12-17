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
from unittest.mock import Mock, call, patch

from travel_workflow import Workspace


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
    project.GetUniqueId.return_value = "new-project"
    manager.GetProjectListInCurrentFolder.return_value = []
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
        clip.GetEnd.return_value = (
            request["recordFrame"] + clip.GetDuration.return_value
        )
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


def studio_openings(root, plan, tools):
    work = Workspace(Path(sys.argv[1]).resolve(), root.resolve())
    work.cache = root
    design = {
        "composition": "LocationIntro", "location": "Łódź", "serif": True,
        "color": "amber", "start": 1, "end": 4,
    }

    def revision(doc):
        return {key: doc[key] for key in ("version", "source")}

    with work.studio() as api:
        trip = api("/api/trips", {"name": "Test", "collections": ["demo"], "offset": 0})["id"]
        project = api("/api/projects", {
            "trip": trip, "kind": "reel", "title": "Test", "goal": "",
            "source": "Manual", "assets": [1],
        })["id"]
        timeline = f"/api/projects/{project}/timeline"
        preview = f"/api/v1/projects/{project}/openings"
        before = api(timeline, {**revision(api(timeline)), "change": {"plan": plan}})
        request = {"revision": revision(before), "design": design}
        data = api(preview, request)
        assert data["renderer"] and data["version"] == 1 and data["frames"] == 6
        assert data["props"]["location"] == "Łódź" and data["props"]["serif"]
        assert not any(key in json.dumps(data) for key in (str(root), "plate.mp4", "card/"))
        module = Path(__file__).resolve().parents[2] / "remotion"
        for response in (api("/openings.js"), json.dumps(data).encode()):
            assert all(p not in response for p in (bytes(root), bytes(module), b"node_modules/"))
        api(preview, {**request, "design": {**design, "end": 7}}, expected=422)
        choice = {"design": design, "fingerprint": data["fingerprint"]}
        edit = {**revision(before), "change": {"remotion": choice}}
        api(timeline, {**revision(before), "change": {"remotion": {**choice, "fingerprint": "bad"}}}, expected=409)
        saved = api(timeline, edit)
        assert saved["remotion"] == choice and saved["undo"] == before["version"]
        api(preview, request, expected=409)
        api(timeline, edit, expected=409)
        api(timeline + "/render", revision(before), expected=409)
        assert "remotion" not in api(timeline + "?version=" + str(before["version"]))["draft"]
    # Keep the optional browser bundle but remove Node from the Studio process.
    (tools / "lsof").symlink_to(shutil.which("lsof"))
    with patch.dict(os.environ, PATH=str(tools)), work.studio() as api:
        assert not api(preview, {"revision": revision(saved), "design": design})["renderer"]
        api(timeline + "/render", revision(saved), expected=503)
    with work.studio() as api:
        assert api(timeline)["draft"]["remotion"] == choice
        job = api(timeline + "/render", revision(saved))
        deadline = time.monotonic() + 360
        while api("/api/direction/runs")["busy"]:
            assert time.monotonic() < deadline
            time.sleep(0.5)
        assert api("/api/direction/runs")["failed"] != job["id"]
        output = root / "edits" / job["id"]
        blue = pixel(output / "vertical.mp4", 112, 600)[2::3]
        assert len(blue) == 6 and min(blue[0], *blue[4:]) > 200 and max(blue[1:4]) < 160, blue
        for args in (["--cut", output], ["--project", str(project), "--version", str(saved["version"])]):
            exported = work.cli("edit-plan", root, *args)
            assert exported["version"] == 2 and exported["overlays"][0]["design"] == design
        restored = api(timeline, {**revision(api(timeline)), "change": {"restore": before["version"]}})
        assert "remotion" not in restored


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
    studio_openings(root, json.loads(plan.read_text()), tools)
    for change in (
        {"composition": "other"},
        {"composition": "PhotoReveal", "shot": 0},
        {"composition": "PhotoReveal", "shot": 1},
        {"composition": "TravelRoute", "route": "Missing"},
        {"composition": "KineticCaptions"},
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


def coverage(movie):
    frames = run(
        "ffmpeg",
        "-v",
        "error",
        "-i",
        movie,
        "-vf",
        "alphaextract,scale=90:160:flags=area,format=gray",
        "-f",
        "rawvideo",
        "-",
    )
    size = 90 * 160
    assert len(frames) == size * 3
    visible = []
    for offset in range(0, len(frames), size):
        pixels = frames[offset : offset + size]
        active = [i for i, a in enumerate(pixels) if a > 80]
        assert all(8 <= i % 90 < 79 and 21 <= i // 90 < 126 for i in active)
        visible.append(bool(active))
    return visible


def stale_photo_choice(root, plan):
    work = Workspace(Path(sys.argv[1]).resolve(), root.resolve())
    work.db = root / "photos.sqlite"
    work.cache = root
    work.cli("scan", "demo", root / "card", "--probe")
    work.cli("analyze", root / "card", "3")
    with work.studio() as api:
        trip = api("/api/trips", {"name": "Photos", "collections": ["photos", "demo"], "offset": 0})["id"]
        project = api("/api/projects", {
            "trip": trip, "kind": "reel", "title": "Photos", "goal": "",
            "source": "Manual", "assets": [1, 2, 3],
        })["id"]
        timeline = f"/api/projects/{project}/timeline"

        def revision():
            state = api(timeline)
            return {key: state[key] for key in ("version", "source")}

        api(timeline, {**revision(), "change": {"plan": plan}})
        design = {"composition": "PhotoReveal", "shot": 0, "color": "white", "start": 0, "end": 3}
        data = api(f"/api/v1/projects/{project}/openings", {"revision": revision(), "design": design})
        choice = {"design": design, "fingerprint": data["fingerprint"]}
        saved = api(timeline, {**revision(), "change": {"remotion": choice}})
        swapped = {**plan, "shots": list(reversed(plan["shots"]))}
        for path in (timeline + "/preview", timeline):
            api(path, {**revision(), "change": {"plan": swapped}}, expected=409)
        assert api(timeline)["draft"] == saved
        args = ["edit-plan", root, "--project", str(project), "--version", str(saved["version"])]
        assert work.cli(*args)["overlays"][0]["revision"] == choice["fingerprint"]
        jpg = root / "1.jpg"
        original = jpg.read_bytes()
        try:
            jpg.write_bytes((root / "2.jpg").read_bytes())
            result = subprocess.run(
                [work.binary, "--db", work.db, *args], check=False, capture_output=True
            )
            assert result.returncode and b"stale template" in result.stderr
        finally:
            jpg.write_bytes(original)
        api(timeline, {**revision(), "change": {"remotion": None}})
        api(timeline, {**revision(), "change": {"plan": swapped}})


def templates(root):
    cli = [Path(sys.argv[1]).resolve(), "--db", root / "photos.sqlite"]
    card = root / "photos"
    card.mkdir()
    for i, color in enumerate(("red", "green"), 1):
        jpg = card / f"{i}.jpg"
        run(
            "ffmpeg",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            f"color={color}:s=160x90",
            "-frames:v",
            "1",
            "-threads",
            "1",
            jpg,
        )
        shutil.copyfile(jpg, root / jpg.name)
    scan = json.loads(run(*cli, "scan", "photos", card))
    assert scan["photos"] == 2, scan
    run(*cli, "analyze", card, "1", "2")
    plan = root / "photos.json"
    plan.write_text(
        json.dumps(
            {
                "version": 1,
                "name": "Światło",
                "shots": [{"asset": i, "start_ms": 0, "frames": 3} for i in (1, 2)],
            }
        )
    )
    stale_photo_choice(root, json.loads(plan.read_text()))
    plain = root / "source"
    run(*cli, "render", plan, root, plain)
    (plain / "captions").mkdir()
    (plain / "captions/cues.json").write_text(
        json.dumps(
            [
                {"start": 0, "end": 2, "text": "Zażółć gęślą jaźń"},
                {"start": 3, "end": 6, "text": "Łódź " * 60},
            ]
        )
    )
    atlas = root / "atlas"
    atlas.mkdir()
    (atlas / "land.geojson").write_text('{"features":[]}')
    (atlas / "routes.json").write_text(
        json.dumps(
            [
                {
                    "name": "Łuk",
                    "origin": "A",
                    "destination": "B",
                    "points": [[11.12345, 50], [11.5, 50.2], [12, 50]],
                }
            ]
        )
    )
    spec = root / "template.json"
    offline = {**os.environ, "PATH": str(root / "tools")}
    photo = root / "1.jpg"
    original = photo.read_bytes()
    photo.write_bytes(b"not a JPEG")
    spec.write_text(
        json.dumps(
            {
                "composition": "PhotoReveal",
                "color": "white",
                "shot": 0,
                "start": 0,
                "end": 1,
            }
        )
    )
    result = subprocess.run(
        [*cli, "render", plan, root, root / "invalid", "--remotion", spec],
        env=offline,
        capture_output=True,
        check=False,
    )
    assert result.returncode and b"remotion-setup" not in result.stderr
    photo.write_bytes(original)
    for name, fields in [
        ("PhotoReveal", {"shot": 0}),
        ("BehindTheShot", {"shot": 1, "note": "Światło " * 15}),
        ("ExposureSettings", {"shot": 0}),
        ("TravelRoute", {"route": "Łuk"}),
        ("ContactSheet", {"shots": [0, 1]}),
        ("KineticCaptions", {}),
        ("BeforeAfter", {"before": 0, "after": 1}),
        ("LocationIntro", {"location": "Ł" * 80}),
    ]:
        print("Checking", name, flush=True)
        design = {"composition": name, "color": "amber", "start": 1, "end": 4, **fields}
        spec.write_text(json.dumps(design))
        cut, output = root / name, root / f"{name}-resolve"
        run(*cli, "render", plain / "edit.json", root, cut, "--remotion", spec)
        edit = json.loads(run(*cli, "edit-plan", root, "--cut", cut, env=offline))
        assert edit["overlays"][0]["design"] == design
        assert edit["schedule"]["frames"] == 6 and edit["fps"] == 30
        assert "11.12345" not in json.dumps(edit) and "data:image" not in json.dumps(
            edit
        )
        run(
            *cli,
            "resolve",
            cut,
            root,
            output,
            "--source",
            f"photos={card}",
            env=offline,
        )
        run(sys.executable, output / "resolve.py")
        handoff = json.loads((output / "handoff.json").read_text())
        assert handoff["remotion"] == {
            k: design[k] for k in ("composition", "color", "start", "end")
        }
        for directory, target in [(cut, "preview"), (output, "4k")]:
            mov = directory / f"remotion-vertical-{target}.mov"
            assert coverage(mov) == [True, name != "KineticCaptions", True], name
            for orientation in ("vertical", "landscape"):
                doc = json.loads((directory / f"{orientation}.otio").read_text())
                gap, clip = doc["tracks"]["children"][1]["children"]
                assert gap["source_range"]["duration"]["value"] == 1
                assert clip["source_range"]["duration"]["value"] == 3
            if name == "BeforeAfter":
                w, h = (720, 1280) if target == "preview" else (2160, 3840)
                rgb = pixel(mov, w // 2, h // 2)
                assert rgb[0] > 180 and rgb[-2] > 80 and rgb[-3] < 30, rgb


with tempfile.TemporaryDirectory() as temp:
    exercise(Path(temp))
    templates(Path(temp))
