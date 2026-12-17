"""Offline preflight and opt-in Resolve Studio import for one private handoff."""

import argparse
import errno
import hashlib
import json
import os
import re
import stat
import sys
import uuid
import wave
from contextlib import contextmanager
from datetime import date, timedelta
from fractions import Fraction
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def diagnose():
    if sys.platform == "darwin":
        base = Path("/Applications/DaVinci Resolve/DaVinci Resolve.app/Contents")
        app, mcp = base / "MacOS/Resolve", base / "Applications/ResolveMCP"
    elif sys.platform == "win32":
        base = Path(os.environ.get("ProgramFiles", r"C:\Program Files"))
        base /= "Blackmagic Design/DaVinci Resolve"
        app, mcp = base / "Resolve.exe", base / "ResolveMCP.exe"
    elif sys.platform.startswith("linux"):
        app, mcp = Path("/opt/resolve/bin/resolve"), Path("/opt/resolve/bin/ResolveMCP")
    else:
        app = mcp = None

    def is_file(path):
        try:
            return path.is_file()
        except OSError:
            # Before Python 3.14 an inaccessible directory can abort the scan.
            return False

    def executable(path):
        if path is None:
            return "unknown layout"
        return "found" if is_file(path) and os.access(path, os.X_OK) else "not found"

    module = any(is_file(Path(p) / "DaVinciResolveScript.py") for p in sys.path)
    return {
        "resolve": executable(app),
        "scripting_module": "found" if module else "not found",
        "native_mcp": executable(mcp),
        "live_connection": "unverified",
        "voice_isolation": "unverified",
    }


class CheckError(RuntimeError):
    """Only path-free bridge messages may be shown to the user."""


def require(ok, message):
    if not ok:
        raise CheckError(message)
    return ok


def play_frames(shot):
    if not shot.get("speed"):
        return shot["frames"]
    spans = shot["speed"]
    require(
        sum(span["source"] for span in spans) == shot["frames"]
        and all(
            type(span[key]) is int and span[key] > 0
            for span in spans
            for key in ("source", "output")
        ),
        "Bad speed curve",
    )
    return sum(span["output"] for span in spans)


def check_range(segment, media):
    start, frames = segment["start_ms"], segment["frames"]
    require(
        type(start) is int and start >= 0 and type(frames) is int and frames > 0,
        "Bad range",
    )
    if media["fps"] is None:
        require(start == 0, "Bad still offset")
        return
    require(Fraction(media["fps"]) > 0, "Bad camera rate")
    # edit::check_range uses the indexed clock. The mounted camera can differ by 70 ms.
    duration = media.get("indexed_duration_ms", media["duration_ms"])
    require(abs(duration - media["duration_ms"]) <= 70, "Camera duration mismatch")
    require(
        start < duration and frames * 1000 <= (duration - start) * 30 + 500,
        "Selection exceeds camera duration",
    )


def check(root):
    data = json.loads((root / "handoff.json").read_text(encoding="utf-8"))
    require(data["version"] == 1 and data["fps"] == 30, "Unsupported handoff")
    require(
        data["formats"] == {"vertical": [2160, 3840], "landscape": [3840, 2160]},
        "Bad timeline dimensions",
    )
    require(data["tracks"] == ["Dialogue", "Ambience", "FX", "Music"], "Bad tracks")
    files = set()
    for media in data["media"].values():
        files.add(media["path"])
        if media["proxy"]:
            files.add(media["proxy"])
    at = source_frames = 0
    for index, entry in enumerate(data["shots"]):
        shot = entry["shot"]
        key = str(shot["asset"]) + ("-full" if shot.get("jpeg_digest") else "")
        check_range(shot, data["media"][key])
        if shot.get("speed"):
            key = f"retimed-{index}"
        require(
            entry["media"] == key and key in data["media"] and entry["at"] == at,
            "Bad cut",
        )
        source_frames += shot["frames"]
        at += play_frames(shot)
        look = (shot.get("finish") or {}).get("settings", {}).get("look", shot["look"])
        if isinstance(look, dict):
            cube = f"grade-{index}.cube"
            require(
                data["media"][key]["fps"]
                and entry["lut"] == cube
                and data["sha256"].get(cube) == look["lut"]["sha256"],
                "Bad packaged LUT identity",
            )
            files.add(cube)
        else:
            require(entry["lut"] is None, "Unexpected packaged LUT")
    require(at == data["frames"] and at > 0, "Timeline length mismatch")
    layers = {f"remotion-{name}-4k.mov" for name in data["formats"]}
    if "remotion" in data:
        layer = data["remotion"]
        require(
            set(layer) == {"composition", "color", "start", "end"}
            and layer["composition"] in (
                "Progress", "PhotoReveal", "BehindTheShot", "ExposureSettings",
                "TravelRoute", "ContactSheet", "KineticCaptions", "BeforeAfter",
                "LocationIntro",
            )
            and layer["color"] in ("amber", "white")
            and type(layer["start"]) is int
            and type(layer["end"]) is int
            and 0 <= layer["start"] < layer["end"] <= at
            and layer["end"] - layer["start"] <= 300,
            "Bad Remotion layer",
        )
        files.update(layers)
    else:
        require(layers.isdisjoint(data["sha256"]), "Missing Remotion layer")
    for segment in data["audio"]:
        media = data["media"][str(segment["asset"])]
        check_range(segment, media)
        require(
            media["fps"]
            and 0 <= segment["at_frame"] <= source_frames - segment["frames"],
            "Bad audio range",
        )
    files.update(name + ".wav" for name in data["tracks"])
    if data["captions"]:
        files.add("speech.srt")
    require(files <= data["sha256"].keys(), "Missing checksum")
    for name, expected in data["sha256"].items():
        path = root / name
        require(path.is_file() and not path.is_symlink(), "Missing or linked media")
        with path.open("rb") as stream:
            digest = hashlib.sha256()
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        require(digest.hexdigest() == expected, "Media changed since export")
    for name in data["tracks"]:
        with wave.open(str(root / (name + ".wav")), "rb") as wav:
            require(
                wav.getframerate() == 48000
                and wav.getnchannels() == 2
                and wav.getnframes() == at * 1600,
                "Stem length or format mismatch",
            )
    return data


def framing(shot, resolution, size):
    if shot.get("fit"):
        return {"Scaling": 2}
    match = require(re.fullmatch(r"(\d+)\s*x\s*(\d+)", resolution), "Bad resolution")
    w, h = map(int, match.groups())
    width, height = size
    scale = max(width / w, height / h)
    curve = (shot.get("finish") or {}).get("curve") if height > width else None
    x = curve[0] if curve else shot["focus_x"]

    def offset(focus, source, target):
        edge = max(0, (source * scale - target) / 2)
        return min(edge, max(-edge, (focus - 0.5) * source * scale))

    return {
        "Scaling": 3,
        "Pan": -offset(x, w, width),
        "Tilt": offset(shot["focus_y"], h, height),
    }


def grade(shot):
    gains = (shot.get("finish") or {}).get("gains") or [1, 1, 1]
    slope = [gain * 2 ** shot["exposure"] for gain in gains]
    return {
        "NodeIndex": "1",
        "Slope": " ".join(str(value) for value in slope),
        "Offset": "0 0 0",
        "Power": "1 1 1",
        "Saturation": "1",
    }


UNTITLED = "Untitled Project"


def project_id(project):
    uid = project.GetUniqueId()
    require(type(uid) is str and uid.strip(), "Missing project identity")
    return uid


def check_empty_project(active):
    count = active.GetTimelineCount()
    require(
        type(count) is int and count == 0 and active.GetCurrentTimeline() is None,
        "Cannot verify empty timeline list",
    )
    pool = require(active.GetMediaPool(), "Cannot inspect media pool")
    root = require(pool.GetRootFolder(), "Cannot inspect media pool")
    # Even an empty child bin is user-created state.
    for items in (
        root.GetClipList(),
        root.GetSubFolderList(),
        active.GetRenderJobList(),
    ):
        require(type(items) is list and not items, "Cannot verify empty project")
    photos = active.GetPhotoAlbumCount()
    require(
        type(photos) is int and photos == 0 and active.GetCurrentPhotoAlbum() is None,
        "Cannot verify empty photo albums",
    )
    gallery = require(active.GetGallery(), "Cannot inspect gallery")
    albums = gallery.GetGalleryStillAlbums()
    require(type(albums) is list, "Cannot inspect gallery albums")
    for album in albums:
        stills = require(album, "Cannot inspect gallery album").GetStills()
        require(type(stills) is list and not stills, "Cannot verify empty gallery")


def names(values, kind):
    message = f"Cannot verify {kind} list"
    require(type(values) is list, message)
    require(all(type(v) is str and v.strip() for v in values), message)
    if kind == "folder":
        require(
            all(
                v not in (".", "..") and not re.search(r"[/\\\x00]", v) for v in values
            ),
            message,
        )
    require(len({v.strip().casefold() for v in values}) == len(values), message)
    return sorted(values)


def project_names(manager, name, placeholder):
    projects = names(manager.GetProjectListInCurrentFolder(), "project")
    existing = {n.strip().casefold() for n in projects}
    require(name.casefold() not in existing, "Project name already in use")
    if placeholder:
        require(
            UNTITLED.casefold() not in existing, "Untitled Project is already saved"
        )
    return projects


def database(manager):
    info = manager.GetCurrentDatabase()
    require(
        type(info) is dict
        and {"DbType", "DbName"} <= info.keys()
        and all(type(v) is str and v.strip() for v in info.values()),
        "Cannot verify project library",
    )
    return info.copy()


def current_folder(manager, library):
    folder = manager.GetCurrentFolder()
    require(
        type(folder) is str
        and (folder.strip() or (folder == "" and library["DbType"] == "Disk")),
        "Cannot identify current folder",
    )
    return folder


def check_active(manager, uid):
    active = manager.GetCurrentProject()
    require(
        (active is None and uid is None)
        or (active and active.GetName() == UNTITLED and project_id(active) == uid),
        "Active project changed",
    )
    return active


def inspect_library(manager, uid, name):
    library = database(manager)
    start = current_folder(manager, library)
    trail = []
    root = None
    listings = {}

    def verify(folder):
        require(database(manager) == library, "Project library changed")
        require(current_folder(manager, library) == folder, "Project folder changed")
        check_active(manager, uid)

    def contents(folder):
        verify(folder)
        children = names(manager.GetFolderListInCurrentFolder(), "folder")
        projects = project_names(manager, name, True)
        verify(folder)
        listing = children, projects
        require(
            listings.setdefault(folder, listing) == listing, "Project library changed"
        )
        return children

    def open_child(parent, child):
        verify(parent)
        require(manager.OpenFolder(child) is True, "Cannot open project folder")
        verify(child)

    def restore(complete):
        require(database(manager) == library, "Project library changed")
        check_active(manager, uid)
        if root is not None:
            require(manager.GotoRootFolder() is True, "Cannot verify library root")
            verify(root)
        elif pending is not None:
            # The ascent succeeded but the parent name is unreadable. Undo only
            # that step, after independently confirming the child is listed.
            children = names(manager.GetFolderListInCurrentFolder(), "folder")
            require(pending in children, "Cannot restore project folder")
            require(database(manager) == library, "Project library changed")
            check_active(manager, uid)
            require(manager.OpenFolder(pending) is True, "Cannot reopen project folder")
            verify(pending)
        unchanged = True
        for parent, child in reversed(trail):
            verify(parent)
            children = names(manager.GetFolderListInCurrentFolder(), "folder")
            if complete and unchanged:
                # Defer refusal until we have retraced the verified folder edges.
                projects = names(manager.GetProjectListInCurrentFolder(), "project")
                unchanged = listings[parent] == (children, projects)
            require(child in children, "Cannot restore project folder")
            open_child(parent, child)
        verify(start)
        return unchanged

    def scan(folder, seen):
        key = folder.strip().casefold()
        require(key not in seen, "Ambiguous project folder")
        seen.add(key)
        for child in contents(folder):
            open_child(folder, child)
            scan(child, seen)
            require(
                manager.GotoParentFolder() is True, "Cannot return to parent folder"
            )
            verify(folder)
        contents(folder)

    # GetCurrentFolder only identifies a leaf. Record actual parent edges before
    # visiting other branches, so even an aborted scan has a return route.
    folder = start
    pending = None
    moving = False
    try:
        contents(folder)
        while True:
            moving = True
            moved = manager.GotoParentFolder()
            if moved is False:
                # Disk roots can be "". Verify location separately so a changed
                # project list blocks creation without losing the return route.
                verify(folder)
                moving = False
                contents(folder)
                moving = True
                require(manager.GotoRootFolder() is True, "Cannot verify library root")
                verify(folder)
                root = folder
                moving = False
                contents(folder)
                break
            require(moved is True, "Cannot identify parent folder")
            require(folder != "", "Cannot identify current folder")
            moving = False
            pending = folder
            parent = current_folder(manager, library)
            trail.append((parent, folder))
            pending = None
            require(parent not in listings, "Ambiguous project folder")
            children = contents(parent)
            require(folder in children, "Incomplete folder list")
            folder = parent

        scan(root, set())
        scan(root, set())
    except Exception as failure:
        try:
            require(not moving, "Unverified navigation")
            if root is not None or trail or pending is not None:
                restore(False)
        except Exception as error:
            raise CheckError(
                f"{library_error(failure)}. Cannot restore project folder"
            ) from error
        raise

    try:
        unchanged = restore(True)
    except Exception as error:
        raise CheckError(
            f"{library_error(error)}. Cannot restore project folder"
        ) from error
    require(unchanged, "Project library changed")
    check_empty_project(check_active(manager, uid))
    contents(start)


def library_error(error):
    return str(error) if isinstance(error, CheckError) else "Cannot inspect library"


def check_workspace(manager, name, discard_empty_untitled):
    active = manager.GetCurrentProject()
    if active is None:
        project_names(manager, name, False)
        check_active(manager, None)
        project_names(manager, name, False)
        return None

    require(active and active.GetName() == UNTITLED, "Close the active project first")
    require(
        discard_empty_untitled is True,
        "Switching projects can lose unsaved changes. Save your work first. "
        "Only for a disposable empty Untitled Project, use --discard-empty-untitled.",
    )
    try:
        uid = project_id(active)
        check_empty_project(active)
        inspect_library(manager, uid, name)
    except Exception as error:
        raise CheckError(
            f"{library_error(error)}. Check your Project Manager location. "
            "Use a separate disposable library with no subfolders and retry "
            "from its root with no project open."
        ) from error
    return uid


def read_frame(item, method):
    message = "Cannot verify Resolve timing with " + method
    try:
        value = getattr(item, method)()
    except Exception as error:
        raise CheckError(message) from error
    require(
        type(value) is int or (type(value) is float and value.is_integer()), message
    )
    return int(value)


def clip_duration(clip, expected_start):
    start = read_frame(clip, "GetStart")
    end = read_frame(clip, "GetEnd")
    duration = read_frame(clip, "GetDuration")
    require(start == expected_start, "Clip start mismatch")
    require(duration > 0 and end == start + duration, "Inconsistent clip timing")
    return duration


def set_still_end(clip, end):
    message = "Cannot adjust still duration with SetEnd"
    try:
        accepted = clip.SetEnd(end)
    except Exception as error:
        raise CheckError(message) from error
    return require(accepted is True, message)


def darwin_volume_flags(libc, fd):
    import ctypes

    # Darwin sys/mount.h, 64-bit inode ABI. Python's fstatvfs omits these flags.
    class StatFS(ctypes.Structure):
        _fields_ = [
            ("block_sizes", ctypes.c_uint32 * 2),
            ("counts", ctypes.c_uint64 * 5),
            ("fsid", ctypes.c_int32 * 2),
            ("owner", ctypes.c_uint32),
            ("type", ctypes.c_uint32),
            ("flags", ctypes.c_uint32),
            ("subtype", ctypes.c_uint32),
            ("names", ctypes.c_char * (16 + 1024 + 1024)),
            ("extended_and_reserved", ctypes.c_uint32 * 8),
        ]

    symbol = {"arm64": "fstatfs", "x86_64": "fstatfs$INODE64"}.get(os.uname().machine)
    inspect = getattr(libc, symbol, None) if symbol else None
    volume = StatFS()
    require(
        inspect and inspect(fd, ctypes.byref(volume)) == 0,
        "Cannot verify LUT volume ownership",
    )
    return volume.flags


def check_lut_access(fd):
    if sys.platform != "darwin":
        return
    import ctypes

    libc = ctypes.CDLL(None, use_errno=True)
    flags = darwin_volume_flags(libc, fd)
    # MNT_LOCAL and MNT_IGNORE_OWNERSHIP respectively.
    require(
        flags & 0x1000 and not flags & 0x200000,
        "LUTs require a local volume enforcing ownership",
    )
    # Darwin extended ACLs can grant writes beyond the POSIX mode bits.
    libc.acl_get_fd.restype = ctypes.c_void_p
    ctypes.set_errno(0)
    acl = ctypes.c_void_p(libc.acl_get_fd(fd))
    if not acl:
        require(ctypes.get_errno() == errno.ENOENT, "Cannot inspect LUT ACL")
        return
    try:
        # Darwin sys/acl.h: FIRST_ENTRY=0, NEXT_ENTRY=-1, EXTENDED_DENY=2.
        entry = ctypes.c_void_p()
        tag = ctypes.c_int()
        index = 0
        while libc.acl_get_entry(acl, index, ctypes.byref(entry)) == 0:
            require(
                libc.acl_get_tag_type(entry, ctypes.byref(tag)) == 0 and tag.value == 2,
                "Unsafe LUT ACL",
            )
            index = -1
        require(ctypes.get_errno() == errno.EINVAL, "Cannot inspect LUT ACL")
    finally:
        libc.acl_free(acl)


@contextmanager
def trusted_lut_root(root):
    # Pin each path component. Never follow a link or chmod an existing directory.
    flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY
    require(
        root.anchor == "/" and ".." not in root.parts and root.parent != root,
        "Unsafe LUT root",
    )
    directory = os.open("/", flags)
    try:
        for part in root.parts[1:]:
            # A private directory can still be renamed by its parent's writers.
            check_lut_access(directory)
            parent = os.fstat(directory)
            require(
                parent.st_uid in (0, os.getuid())
                and (not parent.st_mode & 0o022 or parent.st_mode & stat.S_ISVTX),
                "Unsafe LUT root ancestor",
            )
            child = os.open(part, flags, dir_fd=directory)
            os.close(directory)
            directory = child
        info = os.fstat(directory)
        require(
            info.st_uid in (0, os.getuid()) and not info.st_mode & 0o022,
            "Unsafe LUT root",
        )
        check_lut_access(directory)
        yield directory
    finally:
        os.close(directory)


@contextmanager
def lut_directory(root, install):
    flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY
    with trusted_lut_root(root) as directory:
        if install:
            try:
                os.mkdir("Cinebase", 0o700, dir_fd=directory)
            except FileExistsError:
                pass
        child = os.open("Cinebase", flags, dir_fd=directory)
    try:
        check_lut_access(child)
        info = os.fstat(child)
        require(
            info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700,
            "Unsafe Cinebase LUT directory",
        )
        yield child
    finally:
        os.close(child)


def read_cube(path, digest, directory=None):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "Unsafe LUT file")
        if directory is not None:
            check_lut_access(fd)
            require(
                info.st_uid == os.getuid() and not info.st_mode & 0o022,
                "Unsafe LUT file",
            )
        content = stream.read()
    require(
        content and hashlib.sha256(content).hexdigest() == digest,
        "LUT content mismatch",
    )
    return content


def publish_cube(directory, staging, name):
    # A link followed by unlink can leave a second name after a crash.
    import ctypes

    libc = ctypes.CDLL(None, use_errno=True)
    if sys.platform == "darwin":
        rename, exclusive = libc.renameatx_np, 0x4  # RENAME_EXCL
    elif sys.platform.startswith("linux"):
        rename, exclusive = libc.renameat2, 0x1  # RENAME_NOREPLACE
    else:
        raise CheckError("Exclusive LUT installation unavailable")
    rename.argtypes = (
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_uint,
    )
    if rename(directory, os.fsencode(staging), directory, os.fsencode(name), exclusive):
        raise OSError(ctypes.get_errno(), "Cannot publish LUT")


def prepare_lut(root, digest, source=None):
    require(re.fullmatch(r"[a-f0-9]{64}", digest), "Invalid LUT checksum")
    name = digest + ".cube"
    with lut_directory(root, source is not None) as directory:
        try:
            read_cube(name, digest, directory)
            return "reused"
        except FileNotFoundError:
            if source is None:
                raise
        content = read_cube(source, digest)
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        staging = f".{uuid.uuid4().hex}.tmp"
        fd = os.open(staging, flags, 0o600, dir_fd=directory)
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(content)
            read_cube(staging, digest, directory)
            publish_cube(directory, staging, name)
        except BaseException:
            try:
                os.unlink(staging, dir_fd=directory)
            except FileNotFoundError:
                pass
            raise
        read_cube(name, digest, directory)
        return "installed"


def inspect_node(clip):
    try:
        graph = getattr(clip, "GetNodeGraph", None)
        node = graph() if callable(graph) else clip
        current = node.GetLUT(1)
        writable = callable(node.SetLUT)
    except Exception as error:
        raise CheckError("Cannot inspect node 1") from error
    require(
        type(current) is str and current == "" and writable,
        "Node 1 unavailable or already graded",
    )
    return node


def refresh_luts(project):
    try:
        accepted = project.RefreshLUTList()
    except Exception as error:
        raise CheckError("LUT refresh unavailable") from error
    require(accepted is True, "LUT refresh rejected")


def lut_inventory(root, locations, digest):
    # The operator attests the master and all custom roots. Resolve exposes
    # only a relative node name, so every other candidate must be ruled out.
    require(re.fullmatch(r"[a-f0-9]{64}", digest), "Invalid LUT checksum")
    require(locations, "Missing complete LUT inventory including the master")
    require(root in locations, "Selected LUT root absent from active locations")
    identities = []
    for location in locations:
        with trusted_lut_root(location) as directory:
            info = os.fstat(directory)
            identity = (info.st_dev, info.st_ino)
            require(identity not in identities, "Duplicate LUT location")
            identities.append(identity)
            if location == root:
                continue
            try:
                os.stat("Cinebase", dir_fd=directory, follow_symlinks=False)
            except FileNotFoundError:
                continue
        with trusted_lut_root(location / "Cinebase") as other:
            try:
                os.stat(digest + ".cube", dir_fd=other, follow_symlinks=False)
            except FileNotFoundError:
                continue
            raise CheckError("Ambiguous LUT name across active locations")
    return identities


def verify_lut(node, root, digest, locations, identities):
    relative = f"Cinebase/{digest}.cube"
    try:
        value = node.GetLUT(1)
        require(type(value) is str and value == relative, "Unexpected LUT")
        require(lut_inventory(root, locations, digest) == identities, "LUT roots changed")
        prepare_lut(root, digest)
    except Exception as error:
        raise CheckError(
            "Cannot verify node 1 LUT. Import stopped before save. "
            "Inspect the incomplete project and the selected LUT path before retrying."
        ) from error


def check_isolation_request(data, amount):
    require(type(amount) is int and 0 <= amount <= 100, "Invalid Voice Isolation amount")
    if amount == 0:
        return
    sound = data.get("sound")
    require(
        isinstance(sound, dict)
        and sound.get("cleanup", "off") == "off"
        and "cleanup_lock" not in sound
        and sound.get("denoise") is False
        and sound.get("isolate") is False,
        "Cannot verify untreated Dialogue. Re-export with speech cleanup, "
        "denoise and isolation off or omit --voice-isolation.",
    )


def timeline_id(timeline):
    try:
        uid = timeline.GetUniqueId()
    except Exception as error:
        raise CheckError("Cannot verify timeline identity") from error
    require(type(uid) is str and uid.strip(), "Missing timeline identity")
    return uid


def isolate_dialogue(timeline, uid, check_project, amount):
    def active_timeline():
        # Resolve can use the active timeline even on another receiver.
        active = check_project().GetCurrentTimeline()
        require(timeline_id(active) == uid, "Active timeline changed")
        return active

    def check_target():
        try:
            require(
                active_timeline().GetTrackName("audio", 1) == "Dialogue",
                "Expected Dialogue on audio track 1",
            )
            active_timeline()
        except CheckError:
            raise
        except Exception as error:
            raise CheckError("Cannot verify active Voice Isolation target") from error

    def read():
        check_target()
        try:
            state = get(1)
        except Exception as error:
            raise CheckError("Dialogue Voice Isolation read failed") from error
        require(
            isinstance(state, dict)
            and type(state.get("isEnabled")) is bool
            and type(state.get("amount")) is int
            and 0 <= state["amount"] <= 100,
            "Invalid Dialogue Voice Isolation state",
        )
        return state["isEnabled"], state["amount"]

    try:
        get = timeline.GetVoiceIsolationState
        set_state = timeline.SetVoiceIsolationState
    except Exception as error:
        raise CheckError("Track Voice Isolation API unavailable") from error
    require(
        callable(get) and callable(set_state), "Track Voice Isolation API unavailable"
    )
    before = read()
    target = (amount > 0, amount or before[1])
    if before != target:
        state = {"isEnabled": target[0], "amount": target[1]}
        check_target()
        try:
            accepted = set_state(1, state)
        except Exception as error:
            raise CheckError("Dialogue Voice Isolation write failed") from error
        require(accepted is True, "Dialogue Voice Isolation rejected")
    actual = read()
    # Resolve can reset the amount to zero when bypassing an active effect.
    require(
        actual == target or (amount == 0 and actual == (False, 0)),
        "Dialogue Voice Isolation verification failed",
    )
    check_target()
    print(
        f"Dialogue A1 Voice Isolation. Requested enabled={target[0]}, amount={target[1]}. "
        f"Verified enabled={actual[0]}, amount={actual[1]}.",
        file=sys.stderr,
    )


def create(
    resolve,
    root,
    data,
    orientation,
    *,
    discard_empty_untitled=False,
    lut_root=None,
    install_luts=False,
    lut_locations=(),
    voice_isolation=None,
):
    if voice_isolation is not None:
        check_isolation_request(data, voice_isolation)
    manager = require(resolve.GetProjectManager(), "Project manager unavailable")
    name = "Cinebase-" + uuid.uuid4().hex
    previous = check_workspace(manager, name, discard_empty_untitled)
    # The SDK has no atomic check-and-create.
    active = check_active(manager, previous)
    project = require(manager.CreateProject(name), "Cannot create isolated project")
    require(project is not active and project.GetName() == name, "Unexpected project")
    uid = project_id(project)
    require(uid != previous, "Unexpected project identity")

    def check_project():
        current = manager.GetCurrentProject()
        require(
            current and current.GetName() == name and project_id(current) == uid,
            "Active project changed",
        )
        return current

    def change(method, *args, operation="operation"):
        check_project()
        return require(method(*args), f"Resolve rejected {operation} in {name}")

    width, height = data["formats"][orientation]
    for key, value in (
        ("timelineFrameRate", 30),
        ("timelineResolutionWidth", width),
        ("timelineResolutionHeight", height),
    ):
        change(project.SetSetting, key, str(value))
        require(float(project.GetSetting(key)) == value, "Incorrect timeline settings")
    pool = project.GetMediaPool()
    base = pool.GetRootFolder()
    folders = {(): base}

    def folder(parts):
        if parts not in folders:
            folders[parts] = change(pool.AddSubFolder, folder(parts[:-1]), parts[-1])
        return folders[parts]

    def ingest(parts, path):
        change(pool.SetCurrentFolder, folder(parts))
        items = change(pool.ImportMedia, [str(root / path)])
        require(len(items) == 1, "Expected one media item")
        return items[0]

    media = {}
    for key, source in data["media"].items():
        day = source["day"]
        label = (
            "Undated" if day is None else str(date(1970, 1, 1) + timedelta(days=day))
        )
        event = "Event " + str(source["event"]) if source["event"] else "Unassigned"
        item = ingest((label, event), source["path"])
        if source["proxy"]:
            change(item.LinkProxyMedia, str(root / source["proxy"]), operation="proxy link")
        media[key] = item
    stems = [ingest(("Audio",), track + ".wav") for track in data["tracks"]]
    if "remotion" in data:
        overlay = ingest(("Overlays",), f"remotion-{orientation}-4k.mov")
    if data["captions"]:
        ingest(("Subtitles",), "speech.srt")
    change(pool.SetCurrentFolder, base)
    timeline = change(pool.CreateEmptyTimeline, orientation)
    if voice_isolation is not None:
        timeline_uid = timeline_id(timeline)
    change(project.SetCurrentTimeline, timeline)
    start = read_frame(timeline, "GetStartFrame")
    placements = []

    def append(item, kind, track, at, frames, first=0, rate=30, *, still=False):
        record = start + at
        request = {
            "mediaPoolItem": item,
            "mediaType": kind,
            "trackIndex": track,
            "recordFrame": record,
            "startFrame": float(first),
            "endFrame": float(first + frames * rate / 30),
        }
        added = change(pool.AppendToTimeline, [request])
        require(len(added) == 1, "Unexpected clip count")
        clip = added[0]
        duration = clip_duration(clip, record)
        if still and duration != frames:
            # Resolve can ignore endFrame for PNGs. SetEnd uses timeline coordinates.
            change(set_still_end, clip, record + frames)
            duration = clip_duration(clip, record)
        require(duration == frames, "Clip duration mismatch")
        placements.append((clip, record, frames))
        return clip

    graded = []
    refreshed = set()

    def apply_lut(clip, cube):
        digest = data["sha256"][cube]
        if lut_root is None:
            return "no --lut-root"
        try:
            inspect_node(clip)
        except CheckError as error:
            return str(error)
        check_project()
        try:
            identities = lut_inventory(lut_root, lut_locations, digest)
            status = prepare_lut(
                lut_root, digest, root / cube if install_luts else None
            )
        except CheckError as error:
            return str(error)
        except (OSError, ValueError, AttributeError, ImportError, NotImplementedError):
            return "LUT or active location missing or inaccessible, or installation failed"
        if status == "installed":
            print(f"Installed cube for {cube}. Discovery pending.", file=sys.stderr)
        if digest not in refreshed or status == "installed":
            check_project()
            try:
                refresh_luts(project)
            except CheckError as error:
                return str(error)
            refreshed.add(digest)
        target = lut_root / "Cinebase" / (digest + ".cube")
        try:
            require(
                lut_inventory(lut_root, lut_locations, digest) == identities,
                "LUT roots changed",
            )
            prepare_lut(lut_root, digest)
            node = inspect_node(clip)
        except CheckError as error:
            return str(error)
        except (OSError, ValueError, AttributeError):
            return "cannot recheck LUT or active locations"
        check_project()
        try:
            accepted = node.SetLUT(1, str(target))
        except Exception as error:
            raise CheckError(
                "SetLUT failed. Inspect the incomplete project before grading."
            ) from error
        require(
            accepted is True,
            "SetLUT rejected. Inspect the incomplete project before grading.",
        )
        verify_lut(node, lut_root, digest, lut_locations, identities)
        graded.append((node, digest, identities))
        return None

    for index, entry in enumerate(data["shots"]):
        shot = entry["shot"]
        item = media[entry["media"]]
        fps = data["media"][entry["media"]]["fps"]
        rate = Fraction(fps or "30")
        first = 0 if shot.get("speed") else shot["start_ms"] * rate / 1000
        clip = append(
            item, 1, 1, entry["at"], play_frames(shot), first, rate, still=fps is None
        )
        size = item.GetClipProperty("Resolution")
        for key, value in framing(shot, size, (width, height)).items():
            change(clip.SetProperty, key, value)
        notes = [shot["subtitle"]]
        if fps:
            cube = entry["lut"]
            reason = apply_lut(clip, cube) if cube else None
            if reason:
                note = (
                    f"Apply {cube} then CDL manually ({reason}). CDL skipped. "
                    "Use the bundled cube and handoff.json. Automatic grading requires "
                    "a trusted --lut-root and --lut-master, every --lut-location and "
                    "--lut-inventory-complete. A shared writable master rules it out."
                )
                notes.append(note)
                print(f"Shot {index + 1}. {note}", file=sys.stderr)
            else:
                change(clip.SetCDL, grade(shot))
        if shot.get("speed"):
            notes.append(f"Retimed from capture {shot['asset']}. See handoff.json")
        if shot["look"] == "log_preview":
            notes.append("Match Log preview manually")
        finish = shot.get("finish") or {}
        if shot.get("pan") or finish.get("curve") or shot["zoom_to"] != 1:
            notes.append("Animate framing from handoff.json")
        if finish.get("settings", {}).get("stabilize"):
            notes.append("Stabilize")
        if shot["fade_out"]:
            notes.append("Fade out")
        if (shot.get("reveal") or {}).get("viewfinder"):
            notes.append("Viewfinder on previous shot")
        change(
            timeline.AddMarker,
            entry["at"],
            "Blue",
            shot["title"] or f"Shot {index + 1}",
            "\n".join(filter(None, notes)),
            1,
        )
    if "remotion" in data:
        layer = data["remotion"]
        if timeline.GetTrackCount("video") < 2:
            change(timeline.AddTrack, "video")
        change(timeline.SetTrackName, "video", 2, "Remotion")
        append(overlay, 1, 2, layer["start"], layer["end"] - layer["start"])
    for track, item in enumerate(stems, 1):
        if timeline.GetTrackCount("audio") < track:
            change(timeline.AddTrack, "audio", "stereo")
        change(timeline.SetTrackName, "audio", track, data["tracks"][track - 1])
        append(item, 2, track, 0, data["frames"])
    # A later append can move an earlier cut without changing the total length.
    for clip, record, frames in placements:
        require(clip_duration(clip, record) == frames, "Clip duration mismatch")
    require(
        read_frame(timeline, "GetStartFrame") == start
        and read_frame(timeline, "GetEndFrame") == start + data["frames"],
        "Timeline drift",
    )
    for node, digest, identities in graded:
        verify_lut(node, lut_root, digest, lut_locations, identities)
    if voice_isolation is not None:
        isolate_dialogue(timeline, timeline_uid, check_project, voice_isolation)
    change(manager.SaveProject)
    if graded:
        print(
            f"Verified LUT before CDL on {len(graded)} shot(s) "
            "using the operator-attested active LUT inventory.",
            file=sys.stderr,
        )
    return name


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--diagnose", action="store_true", help="Inspect local files only"
    )
    mode.add_argument("--create-new", choices=["vertical", "landscape"])
    parser.add_argument(
        "--voice-isolation",
        metavar="AMOUNT",
        help="Set Dialogue track Voice Isolation in a new project "
        "(1–100 to enable, 0 to bypass). Resolve may reset the amount on bypass.",
    )
    parser.add_argument("--lut-root", type=Path, help="Absolute Resolve LUT directory")
    parser.add_argument(
        "--lut-master", type=Path, action="append", help="Active master LUT directory"
    )
    parser.add_argument(
        "--lut-location", type=Path, action="append", default=[],
        help="Repeat for every active custom LUT location, including the selected one",
    )
    parser.add_argument(
        "--lut-inventory-complete",
        action="store_true",
        help="Attest the supplied master and custom locations are complete and active",
    )
    parser.add_argument(
        "--install-luts",
        action="store_true",
        help="Allow creating missing verified cubes under Cinebase",
    )
    parser.add_argument(
        "--discard-empty-untitled",
        action="store_true",
        help="Allow switching away from an empty Untitled Project. "
        "Unsaved changes can be lost. Navigates project folders to verify "
        "the library and returns to the starting folder before creation.",
    )
    args = parser.parse_args()
    if args.voice_isolation is not None:
        if not args.create_new:
            parser.error("--voice-isolation requires --create-new")
        if not re.fullmatch(r"0|[1-9][0-9]?|100", args.voice_isolation):
            parser.error("--voice-isolation requires an integer from 0 to 100")
        args.voice_isolation = int(args.voice_isolation)
    if args.lut_root is not None and not args.create_new:
        parser.error("--lut-root requires --create-new")
    if args.install_luts and args.lut_root is None:
        parser.error("--install-luts requires --lut-root")
    locations = ()
    if args.lut_master or args.lut_location or args.lut_inventory_complete:
        if args.lut_root is None or len(args.lut_master or []) != 1:
            parser.error("LUT inventory requires --lut-root and exactly one --lut-master")
        if args.lut_inventory_complete:
            locations = (*args.lut_master, *args.lut_location)
    if args.discard_empty_untitled and not args.create_new:
        parser.error("--discard-empty-untitled requires --create-new")
    try:
        if args.diagnose:
            print(json.dumps(diagnose()))
            return
        data = check(ROOT)
        if args.voice_isolation is not None:
            check_isolation_request(data, args.voice_isolation)
    except CheckError as error:
        raise SystemExit(f"Offline check failed. {error}") from None
    except (
        OSError,
        ValueError,
        TypeError,
        LookupError,
        AttributeError,
        ArithmeticError,
        EOFError,
        RuntimeError,
        wave.Error,
    ):
        raise SystemExit(
            "Offline check failed. Invalid or unreadable handoff."
        ) from None
    if not args.create_new:
        print("Offline checks passed. Resolve was not contacted.")
        return
    try:
        import DaVinciResolveScript as sdk

        resolve = sdk.scriptapp("Resolve")
    except Exception as error:
        # SDK exceptions can contain private paths and media names.
        raise SystemExit("Resolve scripting unavailable") from error

    try:
        require(resolve, "Resolve scripting unavailable")
        print(
            create(
                resolve,
                ROOT,
                data,
                args.create_new,
                discard_empty_untitled=args.discard_empty_untitled,
                lut_root=args.lut_root,
                install_luts=args.install_luts,
                lut_locations=locations,
                voice_isolation=args.voice_isolation,
            )
        )
    except CheckError as error:
        raise SystemExit(str(error)) from None
    except Exception as error:
        raise SystemExit("Resolve project import failed") from error


if __name__ == "__main__":
    main()
