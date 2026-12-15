"use strict";

const $ = (id) => document.getElementById(id);
const paths = {
  grid: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
  bookmark: "M6 3h12v18l-6-4-6 4z",
  plus: "M12 5v14M5 12h14",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6",
  photo: "M3 4h18v16H3z M3 16l6-6 5 5 3-3 4 4 M16 8h.1",
  video: "M2 5h14v14H2z M16 10l6-4v12l-6-4",
  sort: "M4 5h11M4 10h8M4 15h5 M18 5v14m-4-4 4 4 4-4",
  dense: "M3 3h18v18H3z M9 3v18 M15 3v18 M3 9h18 M3 15h18",
  play: "M6 4v16l13-8z",
  check: "M4 12l5 5L20 6",
  left: "M15 5l-7 7 7 7",
  right: "M9 5l7 7-7 7",
  close: "M5 5l14 14M5 19 19 5",
  download: "M12 3v12m-5-5 5 5 5-5M4 16v5h16v-5",
  refresh: "M20 5v6h-6 M20 11a8 8 0 1 0-1 6",
};
const icon = (name) =>
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8" aria-hidden="true"><path d="' +
  paths[name] +
  '"/></svg>';
document
  .querySelectorAll("[data-icon]")
  .forEach((b) => b.insertAdjacentHTML("afterbegin", icon(b.dataset.icon)));
const state = {
  items: [],
  playable: [],
  boards: [],
  filter: "all",
  saved: false,
  desc: true,
  board: "Moja selekcja",
  limit: 40,
};
let visible = [],
  current,
  sequence = 0,
  timer,
  toastTimer,
  stopAt = null;
const player = $("player");
const unique = (items) => [...new Set(items)];
const boardPicks = () =>
  state.boards.filter((p) => p.board === state.board && inTrip(p.asset));
const same = (a, b) =>
  a.asset === b.asset &&
  a.start_ms === b.start_ms &&
  a.end_ms === b.end_ms &&
  a.board === b.board;
const selected = (p) => state.boards.some((b) => same(p, b));
const file = (i) => i.path.split("/").pop();
const label = (i) => file(i).replace(/^DJI_\d+_(\d+)_D\.\w+$/i, "DJI $1");
const clock = (ms) =>
  [Math.floor(ms / 60000), Math.floor(ms / 1000) % 60]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
const span = (p) => clock(p.start_ms) + " – " + clock(p.end_ms);
const date = (i) =>
  state.trip && state.days[i.id] != null
    ? new Date(state.days[i.id] * 86400000).toLocaleDateString("pl-PL", {
        timeZone: "UTC",
        day: "2-digit",
        month: "2-digit",
        year: "numeric",
      })
    : i.captured?.slice(0, 10).split("-").reverse().join(".") || "";
const options = (id, names, value) =>
  $(id).replaceChildren(
    ...names.map((n) => new Option(n, n, false, n === value)),
  );
function toast(text) {
  $("toast").textContent = text;
  $("toast").hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("toast").hidden = true), 3000);
}
async function api(url, body) {
  const json = body && JSON.stringify(body);
  const res = await fetch(
    "/api/" + url,
    body
      ? {
          method: "POST",
          headers: { "Content-Type": "application/json", "X-Cinebase": "1" },
          body: json,
          keepalive: url.endsWith("/timeline") && new Blob([json]).size <= 60000,
        }
      : {},
  );
  if (!res.ok)
    throw Object.assign(Error("Żądanie nie powiodło się"), {
      status: res.status,
    });
  return res.json();
}
function updateBoards() {
  const names = unique([
    "Moja selekcja",
    state.board,
    ...state.boards.filter((p) => inTrip(p.asset)).map((p) => p.board),
  ]);
  for (const id of ["boards", "destination"]) options(id, names, state.board);
  $("badge").textContent = boardPicks().length;
  $("download").disabled = !boardPicks().length;
}
async function load() {
  const data = await api("library");
  if (document.querySelector("dialog[open]") && state.archive) return;
  Object.assign(state, data);
  state.archive = data.items;
  $("libraryError").hidden = true;
  const backup = data.backup;
  $("backupStatus").hidden = !backup?.enabled;
  if (backup?.enabled) {
    const last = backup.lastSuccess === null
      ? "Brak udanej kopii."
      : "Ostatnia kopia: " +
        new Date(backup.lastSuccess * 1000).toLocaleString("pl-PL") + ".";
    $("backupStatus").textContent = backup.failed
      ? "Błąd kopii zapasowej. Sprawdź dziennik Studio. " + last
      : backup.running
        ? "Tworzę kopię zapasową… " + last
        : last;
  }
  tripView();
  window.dispatchEvent(new Event("cinebase-loaded"));
  $("sync").className =
    "status " +
    (data.sync?.error || data.sync?.failed
      ? "error"
      : data.sync
        ? "ready"
        : "");
  $("report").textContent = !data.sync
    ? "Folder nieaktywny lub trwa pierwszy skan."
    : data.sync.error
      ? "Nie można odczytać folderu."
      : "Skan co 30 s. W bibliotece: " +
        data.items.filter((i) => i.revision).length +
        " zdjęć z Lightrooma. Pominięte przy ostatnim skanie: " +
        data.sync.failed +
        ".";
  updateBoards();
  await render();
}
function entry(item, hit) {
  const pick = {
    board: state.board,
    asset: item.id,
    start_ms: hit?.start_ms ?? 0,
    end_ms: hit?.end_ms ?? item.duration,
  };
  return { item, pick, moment: hit?.moment_id };
}
async function render() {
  const request = ++sequence;
  const q = $("query").value.trim();
  if ($("viewer").open) return;
  if (state.projects) return loadProjects(request);
  if (state.events) return loadEvents(request);
  if (state.culling) return loadCulls(request);
  const source = $("source").value;
  const items = state.items.filter(
    (i) =>
      (!source || source === i.collection) &&
      (state.saved || !state.day || tripDay(i) === state.day) &&
      (!$("exportsOnly").checked || i.revision) &&
      (state.filter === "all" ||
        state.filter === i.kind ||
        (state.filter === "export" && i.revision)),
  );
  const byId = new Map(items.map((i) => [i.id, i]));
  $("tripDays").hidden = !state.trip || state.saved || !state.items.length;
  $("filterOpen").classList.toggle(
    "active",
    !!source || $("exportsOnly").checked,
  );
  if (state.home && !state.saved) {
    visible = [];
    draw();
    return;
  }
  $("boardbar").hidden = !state.saved;
  $("sort").disabled = !!q || state.saved;
  $("sort").innerHTML =
    icon("sort") +
    (q
      ? "Trafność"
      : state.saved
        ? "Kolejność dodania"
        : state.desc
          ? "Najnowsze"
          : "Najstarsze");
  let list;
  if (q) {
    $("info").textContent = "Wyszukiwanie…";
    visible = [];
    draw();
    let hits;
    const params = new URLSearchParams({ q });
    if (source) params.set("collection", source);
    if (state.trip) params.set("trip", state.trip.id);
    if (!state.saved && state.day) params.set("day", state.day);
    if ($("exportsOnly").checked) params.set("kind", "export");
    else if (state.filter !== "all") params.set("kind", state.filter);
    try {
      hits = await api("search?" + params);
    } catch {
      if (sequence === request)
        $("info").textContent =
          "Nie udało się wyszukać. Spróbuj krótszej frazy.";
      return;
    }
    if (sequence !== request) return;
    const direct = items.filter((i) =>
      [label(i), file(i), i.tags, ...i.keywords, visualText(i.id)].some((x) =>
        x.toLowerCase().includes(q.toLowerCase()),
      ),
    );
    const exact = new Set(direct.map((i) => i.id));
    list = direct
      .map((i) => entry(i))
      .concat(
        hits
          .filter((h) => byId.has(h.asset_id) && !exact.has(h.asset_id))
          .map((h) => entry(byId.get(h.asset_id), h)),
      );
  } else {
    list = items
      .sort(
        (a, b) =>
          Number(!!b.revision) - Number(!!a.revision) ||
          (state.desc ? -1 : 1) *
            ((a.captured || "").localeCompare(b.captured || "") || a.id - b.id),
      )
      .map((i) => entry(i));
  }
  if (state.saved) {
    const ids = new Set(list.map((e) => e.item.id));
    list = boardPicks()
      .filter((p) => ids.has(p.asset))
      .map((p) => entry(byId.get(p.asset), p));
  }
  visible = list;
  const movies = list.filter((e) => e.item.kind === "video").length;
  $("info").textContent =
    state.trip && !state.items.length
      ? state.trip.collections.length
        ? "Czekam na pierwsze materiały z przypisanych źródeł."
        : "Ten wyjazd jest pusty. Dodaj źródła w ustawieniach wyjazdu."
      : !list.length
        ? state.saved
          ? "Brak pasujących pozycji. Dodaj kadry z biblioteki przyciskiem +."
          : $("exportsOnly").checked
            ? "Brak eksportów. Zapisz pierwsze zdjęcie JPEG w folderze Lightrooma."
            : "Brak materiałów dla tych filtrów."
        : q
          ? "Wyniki: " +
            list.length +
            " · " +
            (state.semantic ? "Obraz i tekst" : "Tekst")
          : state.trip &&
              !state.saved &&
              !state.day &&
              items.length === state.items.length
            ? ""
            : "Filmy: " + movies + "   ·   Zdjęcia: " + (list.length - movies);
  draw();
}
function draw() {
  $("gallery").replaceChildren(...visible.slice(0, state.limit).map(tile));
  $("more").hidden = visible.length <= state.limit;
}
function tile(e, index) {
  const { item: i, pick: p, moment } = e;
  const photo = i.kind === "photo";
  const f = document.createElement("figure");
  const b = document.createElement("button");
  b.className = "tile";
  b.innerHTML =
    '<span class="frame"><img loading="lazy" alt=""><span class="stamp"></span></span><span class="caption"><b></b><time></time></span>';
  const pic = b.querySelector("img");
  pic.src =
    moment && !photo
      ? "/moment/" + moment
      : "/image/" + i.id + "?v=" + (i.revision || "");
  if (moment && !photo) pic.className = "square";
  const range = moment || p.start_ms || p.end_ms !== i.duration;
  b.querySelector(".stamp").innerHTML =
    icon(photo ? "photo" : "play") +
    (photo
      ? i.revision
        ? "Lightroom"
        : "JPEG"
      : range
        ? span(p)
        : clock(i.duration));
  b.querySelector("b").textContent = label(i);
  b.querySelector("time").textContent = date(i);
  b.onclick = () => openItem(index);
  const mark = document.createElement("button");
  const active = selected(p);
  mark.className = "mark";
  mark.setAttribute("aria-pressed", active);
  mark.setAttribute(
    "aria-label",
    (active ? "Usuń z selekcji " : "Dodaj do selekcji ") +
      state.board +
      " · " +
      label(i),
  );
  mark.title = mark.getAttribute("aria-label");
  mark.innerHTML = icon(active ? "check" : "plus");
  mark.onclick = async () => {
    mark.disabled = true;
    await toggle(p);
    mark.disabled = false;
  };
  f.append(b, mark);
  return f;
}
async function toggle(p) {
  const keep = !selected(p);
  try {
    state.boards = await api("pick", [p, keep]);
    updateBoards();
    if ($("viewer").open) {
      updateSave();
      $("problem").textContent = keep
        ? "Zapisano w selekcji „" + p.board + "”."
        : "Usunięto z selekcji.";
    } else {
      toast((keep ? "Dodano do: " : "Usunięto z: ") + p.board);
      if (state.saved) await render();
      else draw();
    }
  } catch {
    if ($("viewer").open)
      $("problem").textContent = "Nie można zapisać. Sprawdź zakres.";
    else toast("Nie udało się zmienić selekcji.");
  }
}
function readPick() {
  const { item: i } = visible[current];
  const ms = (id) => Math.round($(id).valueAsNumber * 1000);
  return {
    board: state.board,
    asset: i.id,
    start_ms: i.kind === "photo" ? 0 : ms("start"),
    end_ms: i.kind === "photo" ? 1 : ms("end"),
  };
}
function updateSave() {
  const p = readPick();
  const valid =
    p.start_ms >= 0 &&
    p.start_ms < p.end_ms &&
    p.end_ms <= visible[current].item.duration;
  $("save").disabled = $("play").disabled = !valid;
  $("save").textContent = selected(p) ? "Usuń z selekcji" : "Dodaj do selekcji";
  $("problem").textContent = valid ? "" : "Wybierz zakres w obrębie nagrania.";
}
function openItem(index) {
  if (!visible[index]) return;
  ++sequence;
  current = index;
  const { item: i, pick: p } = visible[current];
  const video = i.kind === "video";
  const ready = video && state.playable.includes(i.id);
  stopAt = null;
  player.pause();
  player.removeAttribute("src");
  showInsights(i.id, ready);
  gradingPanel(i, ready);
  player.hidden = !ready;
  $("still").hidden = ready;
  $("fromPhoto").hidden = video || !/\.jpe?g$/i.test(i.path);
  $("still").src = "/image/" + i.id;
  $("trim").hidden = !video;
  for (const key of ["play", "setIn", "setOut"]) $(key).hidden = !ready;
  $("filename").textContent = file(i);
  $("tripCover").hidden = !state.trip;
  $("tripCover").onclick = () => saveCover(i);
  $("meta").textContent = [
    i.collection,
    i.camera,
    i.captured?.slice(0, 19).replace("T", " "),
    i.rating > 0 ? "★".repeat(i.rating) : "",
    ...i.keywords,
    video && !ready ? "Proxy niedostępne" : "",
    i.tags,
  ]
    .filter(Boolean)
    .join("  ·  ");
  $("prev").disabled = index === 0;
  $("next").disabled = index === visible.length - 1;
  $("start").value = p.start_ms / 1000;
  $("end").value = p.end_ms / 1000;
  $("start").max = $("end").max = i.duration / 1000;
  if (ready) {
    player.poster = $("still").src;
    player.onloadedmetadata = () => {
      player.currentTime = p.start_ms / 1000;
    };
    player.src = "/video/" + i.id;
  }
  updateSave();
  if (!$("viewer").open) $("viewer").showModal();
}
$("play").onclick = () => {
  const p = readPick();
  stopAt = p.end_ms / 1000;
  player.currentTime = p.start_ms / 1000;
  player
    .play()
    .catch(() => ($("problem").textContent = "Nie można odtworzyć proxy."));
};
player.ontimeupdate = () => {
  if (stopAt !== null && player.currentTime >= stopAt) {
    player.pause();
    stopAt = null;
  }
};
for (const [id, input] of [
  ["setIn", "start"],
  ["setOut", "end"],
]) {
  $(id).onclick = () => {
    $(input).value = Math.min(player.currentTime, Number($(input).max)).toFixed(
      3,
    );
    updateSave();
  };
  $(input).oninput = updateSave;
}
$("prev").onclick = () => openItem(current - 1);
$("next").onclick = () => openItem(current + 1);
$("save").onclick = () => toggle(readPick());
$("close").onclick = () => $("viewer").close();
$("viewer").onclose = () => {
  player.pause();
  player.removeAttribute("src");
  player.load();
  render();
};
function chooseBoard(name) {
  state.board = name;
  updateBoards();
  if ($("viewer").open) updateSave();
  else render();
}
for (const id of ["boards", "destination"])
  $(id).onchange = (e) => chooseBoard(e.target.value);
$("addBoard").onclick = $("create").onclick = () => {
  $("boardName").value = "";
  $("newBoard").showModal();
  $("boardName").focus();
};
$("cancel").onclick = () => $("newBoard").close();
$("boardForm").onsubmit = (e) => {
  e.preventDefault();
  const name = $("boardName").value.trim();
  if (!name) return;
  $("newBoard").close();
  chooseBoard(name);
};
$("download").onclick = () => exportSelection(boardPicks());
function exportSelection(items) {
  const url = URL.createObjectURL(
    new Blob([JSON.stringify({ version: 1, items }, null, 2)], {
      type: "application/json",
    }),
  );
  const link = document.createElement("a");
  link.href = url;
  link.download = "cinebase-selection.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}
function changeView(saved) {
  state.saved = saved;
  $("exportsOnly").checked = false;
  $("source").value = "";
  $("query").value = "";
  $("filters").firstElementChild.click();
}
$("all").onclick = () => goTrips("#trips");
$("filterOpen").onclick = () => {
  $("filterTray").hidden = !$("filterTray").hidden;
};
$("exportsOnly").onchange = () => render();
$("findOpen").onclick = () => {
  $("form").hidden = false;
  $("query").focus();
};
$("findClose").onclick = () => {
  $("query").value = "";
  $("form").hidden = true;
  render();
};
$("filters").onclick = (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  state.filter = b.dataset.filter;
  for (const tab of $("filters").children)
    tab.setAttribute("aria-pressed", tab === b);
  state.limit = 40;
  render();
};
$("source").onchange = () => render();
$("sort").onclick = () => {
  state.desc = !state.desc;
  render();
};
$("density").onclick = () => $("gallery").classList.toggle("dense");
$("more").onclick = () => {
  state.limit += 40;
  draw();
};
$("sync").onclick = () => $("lightroomStatus").showModal();
$("dismiss").onclick = () => $("lightroomStatus").close();
$("refresh").onclick = () => {
  $("lightroomStatus").close();
  reload();
};
$("form").onsubmit = (e) => {
  e.preventDefault();
  clearTimeout(timer);
  render();
};
$("query").oninput = () => {
  clearTimeout(timer);
  ++sequence;
  visible = [];
  draw();
  $("info").textContent = "Wyszukiwanie…";
  state.limit = 40;
  timer = setTimeout(render, 240);
};
document.onkeydown = (e) => {
  if (
    e.target.matches("input,select,textarea") ||
    $("director").open ||
    $("storyDesk").open ||
    $("typeLab").open ||
    $("photography").open ||
    $("newBoard").open ||
    $("lightroomStatus").open ||
    $("tripDialog").open ||
    $("cullCompare").open ||
    $("projectMaker").open ||
    $("vlogDesk").open
  )
    return;
  if ($("viewer").open) {
    if (e.target === player) return;
    if (e.key === "ArrowLeft") openItem(current - 1);
    if (e.key === "ArrowRight") openItem(current + 1);
  } else if (e.key === "/" && !$("tripLibrary").hidden) {
    e.preventDefault();
    $("findOpen").click();
  }
};
const reload = () =>
  load().catch(() => {
    $("libraryError").hidden = false;
    $("libraryError").textContent =
      "Brak połączenia. Odśwież stronę, aby spróbować ponownie.";
  });
initProjects();
initTrips();
initCulls();
reload();
setInterval(() => {
  if (
    !document.hidden &&
    !document.querySelector("dialog[open]") &&
    !document.activeElement.matches("input,select")
  )
    reload();
}, 45000);
let insightRequest = 0;
function visualText(id) {
  const v = state.visuals?.[id];
  return v ? [v.description, v.framing, v.motion].join(" · ") : "";
}
async function showInsights(id, ready) {
  const request = ++insightRequest;
  $("insights").hidden = true;
  $("insights").open = false;
  try {
    const { speech, scenes, visual } = await api("insights/" + id);
    if (
      request !== insightRequest ||
      (!speech.length && !scenes.length && !visual)
    )
      return;
    const labels = unique(scenes.map((s) => s.label)).slice(0, 4);
    $("scene").textContent = [
      visual ? "Obraz · " + visual.score + "/100" : "",
      speech.length ? "Transkrypcja (" + speech.length + ")" : "",
      labels.length ? "Sugestie AI · " + labels.join(", ") : "",
    ]
      .filter(Boolean)
      .join("   /   ");
    $("cues").replaceChildren(
      ...(visual
        ? [
            element(
              "p",
              visualText(id) +
                (visual.preferred
                  ? " · Lepszy dubel #" + visual.preferred
                  : ""),
            ),
          ]
        : []),
      ...speech.map((cue) => {
        const b = document.createElement("button");
        b.textContent = clock(cue.start_ms) + "   " + cue.text;
        b.disabled = !ready;
        b.onclick = () => {
          $("start").value = cue.start_ms / 1000;
          $("end").value = cue.end_ms / 1000;
          updateSave();
          $("play").click();
        };
        return b;
      }),
    );
    $("insights").hidden = false;
  } catch {
    if (request === insightRequest) $("insights").hidden = true;
  }
}

const preview = $("preview");
let revisions = [];
function chapters(cut) {
  const list = $("chapters");
  list.replaceChildren();
  list.hidden = !cut.chapters.length || (cut.frames < 1800 && cut.chapters.length < 2);
  if (list.hidden) return;
  const entries = [...cut.chapters];
  if (entries[0].frame > 0) entries.unshift({ frame: 0, title: "POCZĄTEK" });
  for (const entry of entries) {
    const button = document.createElement("button");
    const start = entry.frame / 30;
    button.dataset.start = String(start);
    const time = document.createElement("time");
    time.textContent = clock(start * 1000);
    button.append(time, entry.title);
    button.onclick = () => {
      preview.onloadedmetadata = null;
      preview.currentTime = start;
      preview.play().catch(() => {});
    };
    list.append(button);
  }
}
preview.ontimeupdate = () => {
  const buttons = Array.from($("chapters").children);
  const current = buttons.findLast(
    (b) => Number(b.dataset.start) <= preview.currentTime + 0.001,
  );
  for (const b of buttons)
    b.setAttribute("aria-current", String(current === b));
};
function openRevision() {
  const cut = revisions.find((c) => c.slug === $("revision").value);
  chapters(cut);
  $("gradeReport").hidden = !cut.checks?.length;
  $("gradeNotes").replaceChildren(
    ...(cut.checks || []).map(({ frame, warnings }) => {
      const button = document.createElement("button");
      button.textContent =
        clock((frame * 1000) / 30) +
        " · " +
        warnings.map((w) => gradeWarnings[w]).join(" ");
      button.onclick = () => {
        preview.currentTime = frame / 30;
      };
      return button;
    }),
  );
  $("captioned").hidden = $("saveSrt").hidden = !cut.captions;
  $("typeOpen").hidden = !state.typography;
  $("saveSrt").href = "/cut/" + cut.slug + "/speech.srt";
  screen(
    cut.frames >= 1800 ? "landscape" : cut.captions ? "captioned" : "vertical",
  );
}
function screen(format, keepTime = false) {
  kitScreen($("revision").value, format);
  const root = "/cut/" + $("revision").value + "/";
  refreshMusic($("revision").value);
  refreshGraphics($("revision").value);
  const position = keepTime ? preview.currentTime : 0;
  const resume = keepTime && !preview.paused;
  preview.onloadedmetadata = () => {
    preview.currentTime = position;
    if (resume) preview.play().catch(() => {});
  };
  preview.src = root + format + ".mp4";
  $("saveCut").href = preview.src;
  $("savePlan").href = root + "edit.json";
  $("resolveCommand").textContent =
    "cinebase --db KATALOG resolve CACHE/edits/" +
    $("revision").value +
    " CACHE PAKIET --source KOLEKCJA=FOLDER" +
    (state.trip ? " --trip " + state.trip.id : "");
  $("saveVlog").hidden = !$("revision").value.startsWith("vlog-");
  $("saveVlog").href = root + "vlog.json";
  for (const btn of $("compare").querySelectorAll("[data-slug]"))
    btn.setAttribute(
      "aria-pressed",
      String(btn.dataset.slug === $("revision").value),
    );
  for (const id of ["vertical", "landscape", "captioned"])
    $(id).setAttribute("aria-pressed", String(id === format));
}
async function showCuts(ideaId, selectedSlug, story, versions) {
  try {
    let cuts = await api("cuts");
    if (state.trip && !selectedSlug && !ideaId && !story)
      cuts = cuts.filter((c) => c.assets?.some(inTrip));
    prepareMusic(cuts);
    if (versions) cuts = cuts.filter((c) => versions.includes(c.slug));
    if (ideaId)
      cuts = cuts
        .filter((c) => c.slug.startsWith("idea-" + ideaId + "-"))
        .sort((a, b) => a.slug.localeCompare(b.slug));
    if (story)
      cuts = story.cuts
        .map((v) => cuts.find((c) => c.slug === v.slug))
        .filter(Boolean);
    if (selectedSlug && !cuts.some((c) => c.slug === selectedSlug))
      return toast("Nie znaleziono montażu.");
    if (!cuts.length) return toast("Nie ma jeszcze gotowych montaży.");
    $("revision").replaceChildren(
      ...cuts.map(
        (c) =>
          new Option(
            c.name +
              " · " +
              clock((c.frames * 1000) / 30) +
              " · " +
              new Date(c.modified * 1000).toLocaleString("pl-PL", {
                dateStyle: "short",
                timeStyle: "short",
              }),
            c.slug,
          ),
      ),
    );
    revisions = cuts;
    if (selectedSlug && cuts.some((c) => c.slug === selectedSlug))
      $("revision").value = selectedSlug;
    $("compare").hidden = !ideaId && !story;
    $("revision").hidden = !!ideaId || !!story;
    $("compare").replaceChildren();
    if (story) {
      for (const v of story.cuts) {
        const button = action(
          v.key.toUpperCase() + " · " + Math.round(v.frames / 30) + " s",
          () => {
            const format = $("formats").querySelector(
              'button[aria-pressed="true"]',
            ).id;
            $("revision").value = v.slug;
            $("saveSrt").href = "/cut/" + v.slug + "/speech.srt";
            screen(format);
            preview.play().catch(() => {});
          },
        );
        button.dataset.slug = v.slug;
        $("compare").append(button);
      }
    } else if (ideaId) {
      for (const cut of cuts) {
        const button = action(cut.slug.slice(-1).toUpperCase(), () => {
          const format = $("formats").querySelector(
            'button[aria-pressed="true"]',
          ).id;
          $("revision").value = cut.slug;
          $("saveSrt").href = "/cut/" + cut.slug + "/speech.srt";
          screen(format, true);
        });
        button.dataset.slug = cut.slug;
        $("compare").append(button);
      }
      $("compare").append(
        action("Od początku", () => {
          preview.onloadedmetadata = null;
          preview.currentTime = 0;
          preview.play().catch(() => {});
        }),
      );
    }
    openRevision();
    $("screening").showModal();
  } catch {
    toast("Nie udało się pobrać montaży.");
  }
}
$("revision").onchange = openRevision;
for (const id of ["vertical", "landscape", "captioned"])
  $(id).onclick = () => screen(id, true);
$("dismissCut").onclick = () => $("screening").close();
$("screening").onclose = () => {
  soundSlug = null;
  narration.reset();
  refreshProjects();
  preview.pause();
  preview.removeAttribute("src");
  preview.load();
};

let ideaTimer,
  ideaRequest = 0;
const noteDrafts = new Map();
function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}
function action(text, run) {
  const button = element("button", text);
  button.onclick = run;
  return button;
}
function fillIdea(b) {
  $("ideaSource").value = b.collection;
  $("ideaTitle").value = b.title;
  $("ideaTopic").value = b.topic;
  $("ideaVisual").value = b.visual;
  $("ideaPhoto").value = b.photo || (b.photo_required ? "wait" : "");
  $("ideaUrl").value = b.source || "";
  $("ideaTitle").focus();
  $("ideaForm").scrollIntoView({ block: "start" });
}
function ideaCard({ idea, lines, status }, data) {
  const b = idea.brief,
    id = idea.id;
  const labels = {
    draft: "Do montażu",
    speech: "Brak pasujących wypowiedzi",
    photo: "Czeka na JPEG",
    rendering: "Trwa montaż…",
    ready: "3 wersje",
    failed: "Błąd montażu · sprawdź przebitki i log Studio",
  };
  const card = document.createElement("article");
  const tag = element(
    "small",
    labels[status] +
      " · " +
      new Date(idea.created * 1000).toLocaleDateString("pl-PL"),
  );
  card.append(
    tag,
    element("h2", b.title),
    element("p", b.collection + " · " + b.topic + " / " + b.visual),
  );
  if (b.source) card.append(element("p", "Inspiracja · " + b.source));
  const controls = element("div", "");
  controls.className = "storyActions";
  if (status === "ready") {
    const compare = action("Porównaj A / B / C", () => showCuts(id));
    compare.className = "accent";
    controls.append(compare);
  } else if (status === "draft" || status === "failed") {
    const start = action("Generuj 3 wersje", async () => {
      start.disabled = true;
      try {
        await api("ideas/" + id + "/generate", {});
        await loadIdeas();
      } catch {
        start.disabled = false;
        $("ideaNotice").textContent =
          "Nie można rozpocząć montażu. Odśwież pomysły.";
      }
    });
    start.className = "accent";
    start.disabled = !!data.running || !data.enabled;
    controls.append(start);
  }
  controls.append(action("Użyj jako wzoru", () => fillIdea(b)));
  if (lines.length) {
    const details = element("details", "");
    const seconds =
      lines.reduce((n, l) => n + l.frames, 0) / 30 + (b.photo ? 3 : 0);
    details.append(
      element(
        "summary",
        "Wypowiedzi · " + lines.length + " / " + clock(seconds * 1000),
      ),
    );
    for (const line of lines) {
      const btn = action("", () => {
        const item = state.items.find((i) => i.id === line.asset);
        if (!item) return;
        visible = [
          entry(item, {
            start_ms: line.start_ms,
            end_ms: line.start_ms + Math.round((line.frames * 1000) / 30),
          }),
        ];
        openItem(0);
      });
      const img = new Image();
      img.src = "/image/" + line.asset;
      img.alt = "";
      btn.append(
        img,
        element("span", clock(line.start_ms) + " · " + line.text),
      );
      details.append(btn);
    }
    card.append(details);
  }
  if (b.photo) {
    const img = new Image();
    img.src = "/image/" + b.photo;
    img.alt = "Zdjęcie finałowe";
    card.append(img);
  }
  card.append(controls);
  const form = element("form", "");
  const note = element("input", "");
  note.placeholder = "Uwagi, np. wybieram B";
  note.setAttribute("aria-label", "Uwagi do " + b.title);
  note.maxLength = 900;
  note.value = noteDrafts.get(id) ?? idea.feedback;
  const save = element("button", "Zapisz uwagi");
  note.oninput = () => {
    noteDrafts.set(id, note.value);
    save.textContent = "Zapisz uwagi";
  };
  form.append(note, save);
  form.onsubmit = async (e) => {
    e.preventDefault();
    save.disabled = true;
    try {
      await api("ideas/" + id + "/feedback", note.value);
      noteDrafts.delete(id);
      save.textContent = "Zapisano";
    } catch {
      save.textContent = "Spróbuj ponownie";
    }
    save.disabled = false;
  };
  card.append(form);
  return card;
}
async function loadIdeas() {
  const req = ++ideaRequest;
  clearTimeout(ideaTimer);
  try {
    const data = await api("ideas");
    if (state.trip) {
      data.cards = data.cards.filter((c) =>
        state.trip.collections.includes(c.idea.brief.collection),
      );
      data.suggestions = data.suggestions.filter((c) =>
        state.trip.collections.includes(c.collection),
      );
    }
    if (req !== ideaRequest || !$("director").open) return;
    const poll = () => {
      ideaTimer = setTimeout(loadIdeas, 3500);
    };
    if (
      $("stories").contains(document.activeElement) &&
      document.activeElement.matches("input")
    )
      return poll();
    $("ideaNotice").textContent = !data.enabled
      ? "Montaż wymaga konfiguracji director.json."
      : data.running
        ? "Mac montuje trzy wersje. Możesz zamknąć okno."
        : "A zaczyna się od wypowiedzi. B i C pokazują inne ujęcia pod tym samym głosem.";
    $("stories").replaceChildren(
      ...data.cards.map((card) => ideaCard(card, data)),
    );
    if (!data.cards.length)
      $("stories").append(
        element("p", "Wybierz propozycję z nagrań albo dodaj własny temat."),
      );
    $("prompts").replaceChildren(
      ...data.suggestions.map((b) => {
        const btn = action("", () => fillIdea(b));
        btn.append(
          element("strong", b.title),
          element("span", b.collection + " · " + b.count + " wyp."),
          element("span", b.quote),
        );
        return btn;
      }),
    );
    if (!data.suggestions.length)
      $("prompts").textContent =
        "Brak pasujących wypowiedzi w dostępnych proxy.";
    if (data.running) poll();
  } catch {
    $("ideaNotice").textContent =
      "Nie można pobrać pomysłów. Zamknij i otwórz panel ponownie.";
  }
}
$("ideas").onclick = () => {
  $("stories").replaceChildren();
  $("prompts").replaceChildren();
  const sources = unique(
    state.items.filter((i) => i.kind === "video").map((i) => i.collection),
  );
  options("ideaSource", sources, $("ideaSource").value || $("source").value);
  const photo = $("ideaPhoto").value;
  $("ideaPhoto").replaceChildren(
    new Option("Bez zdjęcia", ""),
    new Option("Czekam na eksport JPEG", "wait"),
    ...state.items
      .filter((i) => i.revision)
      .map((i) => new Option(file(i), i.id)),
  );
  $("ideaPhoto").value = photo;
  $("director").showModal();
  loadIdeas();
};
$("jumpIdeas").onclick = () => $("prompts").scrollIntoView({ block: "start" });
$("dismissIdeas").onclick = () => $("director").close();
$("director").onclose = () => {
  clearTimeout(ideaTimer);
  refreshProjects();
};
$("ideaForm").onsubmit = async (e) => {
  e.preventDefault();
  const photo = $("ideaPhoto").value;
  const submit = e.currentTarget.querySelector("button");
  submit.disabled = true;
  try {
    await api("ideas", {
      title: $("ideaTitle").value.trim(),
      topic: $("ideaTopic").value.trim(),
      source: $("ideaUrl").value.trim(),
      collection: $("ideaSource").value,
      visual: $("ideaVisual").value.trim(),
      photo_required: !!photo,
      photo: Number(photo) || null,
    });
    $("ideaForm").reset();
    await loadIdeas();
    $("stories").scrollIntoView({ block: "start" });
  } catch {
    $("ideaNotice").textContent =
      "Nie udało się zapisać. Sprawdź źródło, słowa i link HTTPS.";
  }
  submit.disabled = false;
};

const discoverOffset = (collection) => {
  if (state.trip?.collections.includes(collection)) return state.trip.offset;
  for (const i of state.items) {
    if (i.collection !== collection || !i.captured?.endsWith("Z")) continue;
    const parts = file(i).match(/^DJI_(\d{4})(\d\d)(\d\d)(\d\d)(\d\d)(\d\d)_/);
    if (!parts) continue;
    const [y, m, d, h, min, s] = parts.slice(1).map(Number);
    const delta =
      (Date.UTC(y, m - 1, d, h, min, s) - Date.parse(i.captured)) / 60000;
    const quarter = Math.round(delta / 15) * 15;
    if (Math.abs(quarter) <= 840 && Math.abs(delta - quarter) < 1)
      return quarter;
  }
  return 0;
};

const importStages = {
  verify: "Sprawdzanie sumy SHA-256",
  proxy: "Przygotowanie podglądu",
  index: "Analiza i indeksowanie",
  speech: "Transkrypcja",
  publish: "Zapis w bibliotece",
};
function importRow(job) {
  const row = element("article", "");
  const info = element("div", "#" + job.id + " · " + job.name);
  const stage = importStages[job.stage];
  const label = {
    queued: "W kolejce",
    running: stage,
    ready: "Gotowe · materiał #" + job.asset,
    cancelled: "Anulowano",
    failed: "Błąd · " + stage,
  }[job.state];
  info.append(element("p", label));
  row.append(info);
  if (job.state === "running") {
    const bar = element("progress", "");
    bar.max = Object.keys(importStages).length;
    bar.value = Object.keys(importStages).indexOf(job.stage) + 1;
    bar.setAttribute("aria-label", label);
    info.append(bar);
  }
  if (job.state !== "ready") {
    const retry = ["failed", "cancelled"].includes(job.state);
    const button = action(retry ? "Ponów" : "Anuluj", async () => {
      button.disabled = true;
      try {
        await api("imports/" + job.id + (retry ? "/retry" : "/cancel"), {});
      } catch {
        toast("Sprawdź stan zadania i wolne miejsce w kolejce.");
      }
      await refreshImports();
    });
    row.append(button);
  }
  return row;
}
let importSnapshot;
async function refreshImports() {
  try {
    const sources = await api("imports");
    $("imports").hidden = !sources.length;
    if (!sources.length) return;
    const jobs = sources.flatMap((s) => s.jobs);
    const pending = jobs.filter((j) => ["running", "queued"].includes(j.state));
    const failed = jobs.filter((j) => j.state === "failed");
    const offline = sources.filter((s) => !s.online && s.checked);
    $("importStatus").textContent =
      " · W toku " + pending.length + " · Błędy " + failed.length +
      (offline.length ? " · Brak połączenia" : "");
    const snapshot = JSON.stringify(sources.map(({ collection, online, jobs }) =>
      [collection, online, jobs]));
    if (snapshot === importSnapshot) return;
    importSnapshot = snapshot;
    $("importSources").replaceChildren(...sources.flatMap((source) => [
      element("h3", source.collection),
      element("p", source.online
        ? "Oczekiwanie na kompletne pliki z sumą SHA-256"
        : "Źródło niedostępne · ponawiam połączenie"),
      ...source.jobs.map(importRow),
    ]));
  } catch {
    $("importStatus").textContent = " · Brak połączenia ze Studio";
  }
}
refreshImports();
setInterval(() => {
  if (!document.hidden && !$("imports").hidden) refreshImports();
}, 5000);
