"""Exercise the local Studio workflow with generated media only."""

import io
import json
import socket
import subprocess
import sys
import tempfile
import time
import zipfile
from contextlib import contextmanager
from http.client import HTTPConnection
from pathlib import Path


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def command(*args):
    return subprocess.check_output(args, text=True)


class Workspace:
    def __init__(self, binary, root):
        self.binary = binary
        self.root = root
        self.db = root / "catalog.sqlite"
        self.card = root / "card"
        self.cache = root / "cache"

    def cli(self, *args):
        return json.loads(command(self.binary, "--db", self.db, *args))

    def ingest(self, font):
        count = self.cli("scan", "card", self.card, "--probe")["videos"]
        check(count >= 2, "Expected at least two recordings")
        videos = self.cli("search", "--collection", "card", "--kind", "video")
        check(len(videos) == count, "Incomplete inventory")
        self.cli("analyze", self.card, *(str(v["id"]) for v in videos))
        result = self.cli("web-cache", "card", self.card, self.cache)
        check(
            result["prepared"] == count and not result["unavailable"],
            f"Expected {count} proxies, prepared {result['prepared']}",
        )
        (self.cache / "director.json").write_text(json.dumps({"caption_font": str(font)}))

    @contextmanager
    def studio(self):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        args = [self.binary, "--db", self.db, "studio", "--cache", self.cache, "--port", str(port)]
        with subprocess.Popen(args, cwd=self.root) as child:
            try:
                for _ in range(100):
                    check(child.poll() is None, "Studio exited before startup")
                    listener = subprocess.run(
                        ["lsof", "-nP", "-a", f"-iTCP:{port}", "-sTCP:LISTEN", "-Fpn"],
                        capture_output=True,
                        text=True,
                        check=False,
                    ).stdout.splitlines()
                    if listener:
                        identity = [s for s in listener if s.startswith(("p", "n"))]
                        check(
                            identity == [f"p{child.pid}", f"n127.0.0.1:{port}"],
                            f"Unexpected listener for PID {child.pid}: {listener}",
                        )
                        break
                    time.sleep(0.1)
                else:
                    raise RuntimeError("Studio startup timed out")
                cwd = command("lsof", "-a", "-p", str(child.pid), "-d", "cwd", "-Fn")
                check(f"n{self.root}" in cwd.splitlines(), "Unexpected Studio workspace")
                with API(child, port) as api:
                    yield api
            finally:
                child.terminate()


class API:
    def __init__(self, child, port):
        self.child = child
        self.http = HTTPConnection("127.0.0.1", port, timeout=120)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.http.close()

    def __call__(self, path, body=None, expected=200):
        check(self.child.poll() is None, "Studio stopped")
        headers = {"Content-Type": "application/json", "X-Cinebase": "1"}
        self.http.request(
            "GET" if body is None else "POST",
            path,
            None if body is None else json.dumps(body).encode(),
            headers,
        )
        reply = self.http.getresponse()
        data = reply.read()
        check(reply.status == expected, f"{path} returned {reply.status}")
        if expected != 200 or reply.headers.get_content_type() != "application/json":
            return data
        return json.loads(data)


def plan(api, trip, kind):
    url = f"/api/slate/{trip}"
    slate = api(url)
    story = next(s for s in slate["stories"] if s["format"] == kind)
    if kind == "vlog":
        check(sum(bool(b["chapter"]) for b in story["beats"]) >= 2, "Missing chapters")
    project = api(url, {"format": kind, "revision": slate["revision"], "approve": True})["project"]
    timeline = f"/api/projects/{project}/timeline"
    doc = api(timeline)
    if kind == "vlog":
        # A minute of footage exercises embedded MP4 chapters as well as Studio navigation.
        edit = doc["draft"]["plan"]
        at = 0
        for shot, audio in zip(edit["shots"], edit["audio"], strict=True):
            check(
                shot["asset"] == audio["asset"] and shot["start_ms"] == 0,
                "Unexpected synthetic source alignment",
            )
            audio["at_frame"] = at
            audio["frames"] = shot["frames"] = 300
            at += shot["frames"]
        api(
            timeline, {"version": doc["version"], "source": doc["source"], "change": {"plan": edit}}
        )
        doc = api(timeline)
    snapshot = timeline + "/" + str(doc["draft"]["version"])
    review = api(snapshot + "/review", {})
    check(b"ftyp" in api(review["url"])[:16], "Missing review movie")
    api(snapshot + "/notes", {"frame": 1, "text": "Sprawdź początek"})
    lock = {
        "version": doc["version"],
        "source": doc["source"],
        "change": {"locks": ["editor", "shots", "audio"]},
    }
    api(timeline, lock)
    api(timeline, lock, expected=409)
    return project, timeline, snapshot


def render(api, trip, project, timeline, snapshot):
    check(api(snapshot + "/notes") == [[1, "Sprawdź początek"]], "Lost note")
    doc = api(timeline)
    check(not doc["stale"] and len(doc["draft"]["locks"]) == 3, "Lost lock")
    request = {"version": doc["version"], "source": doc["source"]}
    job = api(timeline + "/render", request)
    deadline = time.monotonic() + 360
    while api("/api/direction/runs")["busy"]:
        check(time.monotonic() < deadline, "Render timed out")
        time.sleep(0.5)
    check(api("/api/direction/runs")["failed"] != job["id"], "Render failed")
    check(
        api(timeline + "/render", request) == {"id": job["id"], "status": "ready"},
        "Retry did not reuse the completed render",
    )
    projects = api(f"/api/projects/{trip}")["projects"]
    saved = next(p for p in projects if p["id"] == project)
    check(saved["outputs"] == [job["id"]], "Render missing from project history")
    return next(c for c in api("/api/cuts") if c["slug"] == job["id"])


def verify_kit(api, cut, landscape):
    url = "/api/kits/" + cut["slug"]
    body = {
        "landscape": landscape,
        "frame": 1,
        "copy": {"titles": ["Podróż"], "description": "W drodze", "tags": ["film"]},
    }
    report = api(url, body)
    check(report.get("approval") and report.get("cover"), f"Preflight: {report.get('error')}")
    archive = api(url, {**body, "approval": report["approval"]})
    with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
        check(
            bundle.testzip() is None
            and bundle.getinfo("film.mp4").file_size > 0
            and bundle.read("cover.jpg").startswith(b"\xff\xd8"),
            "Invalid private kit",
        )


def finish(work, trip, cut, kind):
    folder = work.cache / "edits" / cut["slug"]
    for name in ("vertical", "landscape"):
        probe = json.loads(
            command(
                "ffprobe",
                "-v",
                "error",
                "-show_streams",
                "-show_chapters",
                "-of",
                "json",
                folder / f"{name}.mp4",
            )
        )
        streams = probe["streams"]
        if kind == "vlog":
            check(
                [c["tags"]["title"] for c in probe["chapters"]]
                == [c["title"] for c in cut["chapters"]],
                "Chapter names changed",
            )
        video = next(s for s in streams if s["codec_type"] == "video")
        check(
            int(video["nb_frames"]) == cut["frames"]
            and (video["width"] > video["height"]) == (name == "landscape")
            and any(s["codec_name"] == "aac" for s in streams),
            "Invalid preview",
        )
    dest = work.root / kind
    result = work.cli(
        "resolve", folder, work.cache, dest, "--trip", str(trip), "--source", f"card={work.card}"
    )
    check(result["frames"] == cut["frames"] and len(result["stems"]) == 4, "Invalid handoff")
    command(sys.executable, dest / "resolve.py")


def synthetic(binary, font):
    with tempfile.TemporaryDirectory() as temp:
        work = Workspace(binary, Path(temp).resolve())
        work.card.mkdir()
        for day in range(1, 7):
            command(
                "ffmpeg",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=320x240:r=30",
                "-f",
                "lavfi",
                "-i",
                f"sine=frequency={day * 300}",
                "-t",
                "11",
                "-metadata",
                f"creation_time=2025-01-0{day}T08:00:00Z",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
                work.card / f"{day}.mp4",
            )
        work.ingest(font)
        with work.studio() as api:
            trip = api("/api/trips", {"name": "Test", "collections": ["card"], "offset": 0})["id"]
            plans = {kind: plan(api, trip, kind) for kind in ("vlog", "cinematic")}
        with work.studio() as api:
            for kind, selection in plans.items():
                cut = render(api, trip, *selection)
                if kind == "vlog":
                    check(len(cut["chapters"]) >= 2, "Lost chapters")
                verify_kit(api, cut, kind == "vlog")
                finish(work, trip, cut, kind)
                print(kind, cut["frames"], "frames, review, kit and offline handoff verified")


if __name__ == "__main__":
    synthetic(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True))
