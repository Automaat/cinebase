"use strict";

const projectKinds = {
  reel: "Rolka",
  photo: "Rolka ze zdjęciem",
  vlog: "Vlog",
  album: "Karuzela",
};
const projectEditors = {};
let activeProject = null;
let projectFilter = "all",
  projectTrip;
const projectItems = () =>
  activeProject
    ? state.items.filter((i) => activeProject.files.has(i.id))
    : state.items;
const projectQuery = () =>
  activeProject ? "?project=" + activeProject.id : "";
const projectScope = () => (activeProject ? { project: activeProject.id } : {});
function refreshProjects() {
  if (state.projects && !document.querySelector("dialog[open]")) render();
}
async function editProject(p) {
  const files = new Set(p.assets);
  if (!p.assets.every(inTrip)) return maker(p);
  await timelineWrites;
  let data;
  try {
    data = await api("projects/" + p.id + "/timeline");
  } catch {
    toast("Nie udało się wczytać szkicu. Sprawdź materiały projektu.");
    return;
  }
  if (state.trip?.id !== p.trip || document.querySelector("dialog[open]"))
    return;
  if (data.version !== p.version) {
    toast("Projekt zmieniono. Otwórz aktualną wersję.");
    return refreshProjects();
  }
  const desk = $(
    p.kind === "vlog"
      ? "vlogDesk"
      : p.kind === "reel"
        ? "storyDesk"
        : "photography",
  );
  desk.querySelector(".viewerTop strong").textContent = p.title;
  desk.querySelector(".projectContext").textContent = [
    projectKinds[p.kind],
    p.source,
    "Pliki · " + p.assets.length,
    p.goal,
  ]
    .filter(Boolean)
    .join("  ·  ");
  desk.dataset.mode = p.kind;
  activeProject = { ...p, files, timeline: openTimeline(p, desk, data) };
  projectEditors[p.kind]();
  desk.scrollTop = 0;
}

function projectCard(p, versions) {
  const card = element("article", "");
  const current = versions[0];
  const album = p.kind === "album";
  const open = () => {
    if (!current) return editProject(p);
    if (album) return showAlbum(current);
    showCuts(
      null,
      current.slug,
      null,
      versions.map((c) => c.slug),
    );
  };
  const frame = action("", open);
  frame.className = "projectFrame";
  frame.setAttribute("aria-label", p.title);
  const cover =
    current?.cover || current?.assets?.find(inTrip) || p.assets.find(inTrip);
  if (cover) {
    const img = new Image();
    img.loading = "lazy";
    img.alt = "";
    img.src =
      album && current ? "/album/" + current.id + "/01.jpg" : "/image/" + cover;
    frame.append(img);
  }
  frame.append(
    element("span", projectKinds[p.kind]),
    element(
      "small",
      current
        ? album
          ? current.slides.length + " zdjęć"
          : clock((current.frames * 1000) / 30)
        : "Szkic",
    ),
  );
  const body = element("div", "");
  body.className = "projectBody";
  const name = action(p.title, open);
  name.className = "projectName";
  body.append(name);
  if (p.goal) body.append(element("p", p.goal));
  const controls = element("div", "");
  controls.className = "projectActions";
  if (current) {
    const history = element("select", "");
    history.setAttribute("aria-label", "Historia wersji · " + p.title);
    history.add(new Option("Wersje · " + versions.length, ""));
    versions.forEach((v, i) =>
      history.add(
        new Option(
          versions.length -
            i +
            " · " +
            (album ? v.slides.length + " zdjęć" : v.name) +
            " · " +
            new Date(v.modified * 1000).toLocaleDateString("pl-PL"),
          i,
        ),
      ),
    );
    history.onchange = () => {
      if (history.value === "") return;
      const v = versions[Number(history.value)];
      history.value = "";
      if (album) showAlbum(v);
      else
        showCuts(
          null,
          v.slug,
          null,
          versions.map((c) => c.slug),
        );
    };
    controls.append(history);
  }
  if (p.id) {
    controls.append(action("Ustawienia", () => maker(p)));
    if (current) controls.append(action("Edytuj", () => editProject(p)));
    else controls.append(action("Kontynuuj", open));
  } else if (state.trip) {
    controls.append(action("Użyj materiałów", () => maker(null, p)));
  }
  body.append(controls);
  card.append(frame, body);
  return card;
}
function showAlbum(a) {
  const strip = $("albumReviewStrip");
  strip.replaceChildren(
    ...a.slides.map((s, i) => {
      const img = new Image();
      img.src =
        "/album/" + a.id + "/" + String(i + 1).padStart(2, "0") + ".jpg";
      img.alt = "Slajd " + (i + 1);
      return img;
    }),
  );
  $("albumReviewText").textContent = a.caption;
  $("albumReviewZip").href = "/album/" + a.id + "/carousel.zip";
  $("albumReview").showModal();
}
let slateRequest = 0;
let requestedStory;
function resetSlate() {
  ++slateRequest;
  requestedStory = null;
  $("slate").open = false;
  $("slateGrid").replaceChildren();
}
async function loadSlate(format) {
  const trip = state.trip?.id;
  const request = ++slateRequest;
  const grid = $("slateGrid");
  const status = $("slateStatus");
  const current = () => trip === state.trip?.id && request === slateRequest;
  grid.replaceChildren();
  if (!trip || !$("slate").open) return;
  status.textContent = "Dobieram ujęcia z wydarzeń…";
  const url = "slate/" + trip;
  try {
    const { revision, stories, recent } = await api(url);
    if (!current()) return;
    status.textContent = stories.length
      ? "Wybierz historię i sprawdź ujęcia. Uwzględnione ostatnie projekty: " + recent.length
      : "Brak ujęć. Dodaj film lub co najmniej dwa zdjęcia JPEG i sprawdź selekcję.";
    const items = new Map(state.items.filter(i => inTrip(i.id)).map(i => [i.id, i]));
    for (const story of stories) {
      const card = element("details", "");
      const heading = element("summary", story.title + " · " + story.beats.length);
      const cover = items.get(story.beats[0].asset);
      if (cover) heading.prepend(tripImage(cover));
      card.append(heading, element("p", story.hook));
      const missing = { quote: "wypowiedzi", broll: "przebitek", jpeg: "zdjęć" };
      for (const [event, gaps] of Object.entries(story.gaps)) {
        if (gaps.length)
          card.append(element("small", "Wydarzenie " + event + " · brak " +
            gaps.map(g => missing[g]).join(", ")));
      }
      for (const b of story.beats) {
        if (b.chapter) card.append(element("strong", b.chapter));
        const item = items.get(b.asset);
        const label = [
          "#" + b.asset, "Wydarzenie " + b.event, "Kamera " + b.camera,
          b.jpeg ? "JPEG" : (b.start_ms / 1000).toLocaleString("pl-PL") + " s",
          !b.jpeg && (b.audio ? (b.speech ? "Głos" : "Tło") : "Bez dźwięku"),
          b.accepted && "Wybrane", b.recent && "Ostatnio użyte",
        ].filter(Boolean).join(" · ");
        const preview = action(label, () => {
          visible = [entry(item, b.jpeg ? null : {
            start_ms: b.start_ms,
            end_ms: Math.min(item.duration, b.start_ms + Math.round(b.frames * 1000 / 30)),
          })];
          openItem(0);
        });
        preview.disabled = !item;
        if (item) preview.prepend(tripImage(item));
        card.append(preview);
      }
      const approve = action("Zatwierdź i utwórz projekt", async () => {
        if (!current()) return;
        approve.disabled = true;
        try {
          await api(url, { revision, format: story.format, approve: true });
          if (state.trip?.id !== trip) return;
          projectFilter = "draft";
          $("slate").open = false;
          toast("Zapisano szkic · " + story.title);
          refreshProjects();
        } catch (error) {
          if (!current()) return;
          if (error.status === 409) {
            toast("Plan się zmienił. Sprawdź nowe propozycje.");
            loadSlate();
          } else {
            approve.disabled = false;
            toast("Nie udało się utworzyć projektu.");
          }
        }
      });
      approve.className = "slateApprove";
      approve.disabled = story.beats.some(b => !items.has(b.asset));
      card.append(approve);
      grid.append(card);
      if (format && story.format === format) {
        card.open = true;
        if (state.projects) {
          heading.focus();
          heading.scrollIntoView();
        }
      }
    }
    if (format && !stories.some((s) => s.format === format))
      status.textContent = format === "vlog"
        ? "Brak propozycji vloga. Sprawdź, czy masz co najmniej dwa nagrania z różnych wydarzeń."
        : "Brak propozycji rolki. Sprawdź nagrania i wybór ujęć.";
  } catch {
    if (current()) status.textContent = "Nie udało się pobrać planu. Otwórz go ponownie.";
  }
}

function showJourney(entries) {
  const steps = $("journeySteps");
  steps.replaceChildren();
  function step(label, hint) {
    const box = element("section", "");
    box.append(element("strong", label), element("p", hint));
    steps.append(box);
    return box;
  }
  const videos = state.items.filter((item) => item.kind === "video");
  const available = new Set(state.playable);
  const ready = videos.filter((item) => available.has(item.id)).length;
  const sources = step(
    "1 · Materiały",
    !videos.length
      ? "Dodaj nagrania do wyjazdu. Sprawdź przypisanie źródeł i import."
      : ready < videos.length
        ? "Brakuje kopii podglądowych. Sprawdź import i uzupełnij pamięć podręczną na komputerze."
        : "Sprawdź kolejność nagrań. Do vloga z rozdziałami wybierz co najmniej dwa wydarzenia.",
  );
  sources.append(
    action("Skrzynka wyjazdów", () => {
      $("tripDigest").open = true;
      $("tripDigest").scrollIntoView();
    }),
    action("Wydarzenia", () => $("eventTab").click()),
  );
  let films = 0;
  for (const [kind, label] of [["reel", "2 · Rolka"], ["vlog", "3 · Vlog"]]) {
    const projects = entries.filter(({ p }) => p.id && p.kind === kind && p.trip === state.trip.id);
    const saved = projects[0]?.p;
    const finished = projects.filter((e) => e.versions.length)
      .sort((a, b) => b.versions[0].modified - a.versions[0].modified)[0];
    const movie = finished?.versions[0];
    if (movie) films++;
    const box = step(label, saved
      ? saved.title + " · W historii sprawdź wersję i dodaj uwagi. Zablokuj oś i zmontuj zapisaną wersję."
      : "Otwórz plan wyjazdu i sprawdź ujęcia przed zatwierdzeniem historii.");
    if (saved) box.append(action("Wróć do projektu", () => editProject(saved)));
    if (movie) {
      const chapters = kind === "vlog" ? " · Rozdziały: " + movie.chapters.length : "";
      box.append(action("Ostatni film · " + finished.p.title + chapters, () =>
        showCuts(null, movie.slug, null, finished.versions.map((v) => v.slug))));
    }
    box.append(action(kind === "reel" ? "Zaplanuj rolkę" : "Zaplanuj vlog", () => {
      const format = kind === "reel" ? "cinematic" : "vlog";
      if ($("slate").open) loadSlate(format);
      else {
        requestedStory = format;
        $("slate").open = true;
      }
      $("slate").scrollIntoView();
    }));
  }
  if (films) step("4 · Kontrola na komputerze",
    "Otwórz film i sprawdź kadr, dźwięk oraz napisy. Wybierz Prywatny pakiet ZIP lub instrukcję montażu w DaVinci Resolve Studio. Nic nie jest publikowane.");
  $("journeyStatus").textContent = "Podglądy: " + ready + "/" + videos.length +
    " · Formaty z filmem: " + films + "/2";
}

async function loadProjects(request) {
  const trip = state.trip?.id || 0;
  if (projectTrip !== trip) {
    resetPublications(trip);
    $("journey").hidden = !trip;
    $("journey").open = false;
    $("journeySteps").replaceChildren();
    $("journeyStatus").textContent = "Wczytuję…";
    $("slate").hidden = !trip;
    projectTrip = trip;
    projectFilter = "all";
    $("projectGrid").replaceChildren();
    $("projectFilters").replaceChildren();
  }
  $("projectStatus").textContent = "Wczytuję projekty…";
  try {
    const [cuts, data, runs, ideas] = await Promise.all([
      api("cuts"),
      api("projects/" + trip),
      api("direction/runs").catch(() => ({ runs: [] })),
      api("ideas").catch(() => ({ cards: [] })),
    ]);
    if (request !== sequence || !state.projects) return;
    const groups = new Map();
    function add(family, v) {
      if (!v.assets.some(inTrip)) return;
      if (!groups.has(family)) groups.set(family, []);
      groups.get(family).push(v);
    }
    for (const c of cuts) add(c.family, c);
    for (const { album, id, modified } of data.albums)
      add("album-" + id, {
        ...album,
        id,
        modified,
        assets: album.slides.map((s) => s.photo.id),
      });
    const used = new Set();
    const entries = data.projects.map((p) => {
      p.outputs.forEach((f) => used.add(f));
      const versions = p.outputs
        .flatMap((f) => groups.get(f) || [])
        .sort((a, b) => b.modified - a.modified);
      return { p, versions };
    });
    for (const [family, versions] of groups) {
      if (used.has(family)) continue;
      const base = versions.find((v) => v.slug === family) || versions.at(-1);
      const story = runs.runs.find((r) => "story-" + r.id === family);
      const idea = ideas.cards.find(
        (c) => "idea-" + c.idea.id === family,
      )?.idea;
      const kind = family.startsWith("album-")
        ? "album"
        : family.startsWith("vlog-")
          ? "vlog"
          : family.startsWith("photo-")
            ? "photo"
            : "reel";
      const title =
        story?.title || idea?.brief.title || base.name || "Karuzela zdjęć";
      entries.push({
        p: {
          kind,
          title,
          assets: unique(versions.flatMap((v) => v.assets)).filter(inTrip),
          goal: story?.goal !== title ? story?.goal : "",
        },
        versions,
      });
    }
    entries.sort(
      (a, b) =>
        Math.max(b.p.modified || 0, b.versions[0]?.modified || 0) -
        Math.max(a.p.modified || 0, a.versions[0]?.modified || 0),
    );
    if (trip) showJourney(entries);
    const filters = [
      ["all", "Wszystkie", () => true],
      ["draft", "Szkice", (e) => !e.versions.length],
      ["done", "Gotowe", (e) => e.versions.length],
    ];
    function paint() {
      const shown = entries.filter(
        filters.find((f) => f[0] === projectFilter)[2],
      );
      $("projectFilters").replaceChildren(
        ...filters.map(([id, text, test]) => {
          const b = action(text + " · " + entries.filter(test).length, () => {
            projectFilter = id;
            paint();
          });
          b.setAttribute("aria-pressed", projectFilter === id);
          return b;
        }),
      );
      $("projectStatus").textContent = shown.length
        ? ""
        : "Nie ma tu jeszcze projektów.";
      $("projectGrid").replaceChildren(
        ...shown.map((e) => projectCard(e.p, e.versions)),
      );
    }
    paint();
  } catch {
    if (request === sequence) {
      $("journeySteps").replaceChildren();
      $("journeyStatus").textContent = "Brak połączenia · odśwież stan";
      $("projectStatus").textContent =
        "Nie udało się odczytać projektów. Odśwież stronę.";
    }
  }
}

let draft,
  initial,
  kind,
  available = [],
  picked = new Set(),
  pool = [],
  highlightIds = [],
  sourceLabel;
async function maker(saved, seed) {
  const trip = state.trip;
  if (!trip) return;
  highlightIds = [];
  const rows = await api("culls/" + trip.id).catch(() => []);
  if (state.trip !== trip || document.querySelector("dialog[open]")) return;
  highlightIds = rows
    .filter(isTop)
    .filter(
      (r) =>
        !state.culling ||
        !state.focusDay ||
        String(state.days[r.asset] ?? "unknown") === state.focusDay,
    )
    .map((r) => r.asset);

  draft = saved;
  initial = saved || seed;
  $("briefError").textContent = "";
  $("briefForm").hidden = true;
  $("formatsList").hidden = false;
  $("makerTitle").textContent = "Nowy projekt";
  $("projectMaker").showModal();
  if (initial) configure(initial.kind);
}

function configure(mode) {
  kind = mode;
  $("formatsList").hidden = true;
  $("briefForm").hidden = false;
  $("makerTitle").textContent =
    (draft ? "Edytuj · " : "Nowy projekt · ") + projectKinds[kind];
  $("briefTitle").maxLength = mode === "vlog" ? 48 : 80;
  $("briefTitle").value = (
    initial?.title || state.name + " · " + projectKinds[mode]
  ).slice(0, $("briefTitle").maxLength);
  $("briefMode").value = mode === "photo" ? "photo" : "reel";
  $("reelKind").hidden = !!draft || !["reel", "photo"].includes(mode);
  $("briefGoal").value = (initial?.goal || "").slice(0, 220);
  $("briefBack").hidden = !!initial;
  $("manualPanel").open = false;
  $("manualSearch").value = "";
  $("briefError").textContent = "";
  const select = $("briefScope");
  select.replaceChildren();
  if (initial)
    select.add(
      new Option(
        draft ? "Zapisane materiały" : "Z wybranego montażu",
        "initial",
      ),
    );
  if (!initial && state.saved && boardPicks().length)
    select.add(new Option("Moja selekcja · " + state.board, "board"));
  if (!initial && state.culling && highlightIds.length && kind !== "album")
    select.add(new Option("Wyróżnione przez AI", "top"));
  if (state.focusDay && kind !== "vlog" && !state.projects)
    select.add(new Option(dayLabel(state.focusDay), "day"));
  select.add(new Option("Cały wyjazd", "all"));
  if (boardPicks().length && !select.querySelector("[value=board]"))
    select.add(new Option("Moja selekcja · " + state.board, "board"));
  if (
    highlightIds.length &&
    kind !== "album" &&
    !select.querySelector("[value=top]")
  )
    select.add(new Option("Wyróżnione przez AI", "top"));
  if (
    !initial &&
    !state.saved &&
    !state.culling &&
    !state.projects &&
    ($("source").value ||
      $("query").value ||
      $("exportsOnly").checked ||
      state.filter !== "all") &&
    visible.length
  ) {
    select.add(new Option("Bieżące wyniki", "results"), 0);
    select.value = "results";
  }
  for (const [day] of groupDays(state.items))
    if ((state.projects || day !== state.focusDay) && kind !== "vlog")
      select.add(new Option(dayLabel(day), "day" + day));
  updateBrief();
}
function updateBrief() {
  if (!draft && ["photo", "reel"].includes(kind)) kind = $("briefMode").value;
  $("briefPrompt").textContent = {
    reel: "Co ma zapamiętać widz? · dla agenta AI",
    photo: "Notatka do rolki",
    album: "Opis karuzeli",
    vlog: "Notatka do vloga",
  }[kind];
  $("briefHint").textContent = {
    reel: "Potrzebna jest wypowiedź z transkrypcją. W edytorze wybierzesz historię lub zlecisz montaż AI.",
    photo: "Wybierz zdjęcie i filmy do opowieści o jego powstaniu.",
    vlog: "Wybierz co najmniej dwa dni z wypowiedziami. Montaż używa jednego źródła wideo.",
    album:
      "Wybierz co najmniej dwa zdjęcia. Układ slajdów zmienisz w edytorze.",
  }[kind];
  const v = $("briefScope").value;
  const ids = {
    initial: initial?.assets,
    top: highlightIds,
    board: boardPicks().map((p) => p.asset),
    results: visible.map((e) => e.item.id),
  }[v];
  const included = ids && new Set(ids);
  pool = state.items.filter(
    (i) =>
      (kind !== "album" || i.kind === "photo") &&
      (!included || included.has(i.id)) &&
      (!v.startsWith("day") || tripDay(i) === (v.slice(3) || state.focusDay)),
  );
  sourceLabel =
    v === "initial" && draft
      ? draft.source
      : $("briefScope").selectedOptions[0].text;
  picked = new Set(pool.map((i) => i.id));
  $("manualSearch").value = "";
  drawFiles();
}

function briefCount() {
  available = pool.filter((i) => picked.has(i.id));
  const video = available.filter((i) => i.kind === "video");
  const photos = available.length - video.length;
  const valid =
    kind === "album"
      ? photos >= 2
      : kind === "photo"
        ? photos && video.length
        : kind === "vlog"
          ? new Set(video.map(tripDay).filter((d) => d !== "unknown")).size >= 2
          : video.length;
  $("briefCount").textContent =
    "Filmy · " + video.length + "    Zdjęcia · " + photos + "    Całe pliki";
  $("briefOpen").disabled = $("briefSave").disabled = !valid;
}
function drawFiles() {
  briefCount();
  if (!$("manualPanel").open) {
    $("manualFiles").replaceChildren();
    return;
  }
  const q = $("manualSearch").value.trim().toLowerCase();
  $("manualFiles").replaceChildren(
    ...pool
      .filter(
        (i) =>
          file(i).toLowerCase().includes(q) ||
          label(i).toLowerCase().includes(q),
      )
      .map((i) => {
        const row = element("label", "");
        const input = element("input", "");
        input.type = "checkbox";
        input.checked = picked.has(i.id);
        input.onchange = () => {
          if (input.checked) picked.add(i.id);
          else picked.delete(i.id);
          briefCount();
        };
        row.append(
          input,
          tripImage(i),
          element("span", label(i)),
          element("small", dayLabel(tripDay(i))),
        );
        return row;
      }),
  );
}
function initProjects() {
  initPublications();
  $("journeyRefresh").onclick = () => load().catch(() => {
    $("journeySteps").replaceChildren();
    $("journeyStatus").textContent = "Brak połączenia · odśwież stan";
  });
  $("slate").ontoggle = () => {
    loadSlate(requestedStory);
    requestedStory = null;
  };
  $("newProject").onclick = () => maker(null);
  $("manualPanel").ontoggle = () => {
    if ($("projectMaker").open) drawFiles();
  };
  $("makerClose").onclick = () => $("projectMaker").close();
  $("albumReviewClose").onclick = () => $("albumReview").close();
  for (const btn of $("formatsList").querySelectorAll("button"))
    btn.onclick = () => configure(btn.dataset.kind);
  $("briefBack").onclick = () => makerStepBack();
  $("briefScope").onchange = $("briefMode").onchange = updateBrief;
  $("manualSearch").oninput = drawFiles;
  $("checkAll").onclick = () => {
    picked = new Set(pool.map((i) => i.id));
    drawFiles();
  };
  $("checkNone").onclick = () => {
    picked.clear();
    drawFiles();
  };
  $("briefForm").onsubmit = async (e) => {
    e.preventDefault();
    const title = $("briefTitle").value.trim();
    if (!title || !available.length) return;
    const launch = e.submitter === $("briefOpen");
    const trip = state.trip.id;
    const input = {
      id: draft?.id,
      version: draft?.version,
      trip,
      kind,
      title,
      goal: $("briefGoal").value.trim(),
      assets: available.map((i) => i.id),
      source: picked.size === pool.length ? sourceLabel : "Wybór ręczny",
    };
    $("briefOpen").disabled = $("briefSave").disabled = true;
    try {
      const p = await api("projects", input);
      if (!state.trip || state.trip.id !== trip || !$("projectMaker").open)
        return;
      $("projectMaker").close();
      projectFilter = "all";
      goTrips("#trip-" + trip + "/projects");
      if (launch) editProject(p);
    } catch {
      $("briefError").textContent =
        "Nie udało się zapisać. Odśwież projekt i sprawdź materiały.";
    } finally {
      briefCount();
    }
  };
  for (const id of ["storyDesk", "photography", "vlogDesk"]) {
    const desk = $(id);
    const context = element("p", "");
    context.className = "projectContext";
    desk.querySelector(".viewerTop").after(context);
    const neutral = desk.querySelector(".viewerTop strong").textContent;
    desk.addEventListener("close", () => {
      activeProject?.timeline?.flush();
      activeProject = null;
      desk.querySelector(".viewerTop strong").textContent = neutral;
      delete desk.dataset.mode;
      context.textContent = "";
      timelineWrites.then(refreshProjects);
    });
  }
}
function makerStepBack() {
  $("briefForm").hidden = true;
  $("formatsList").hidden = false;
  $("makerTitle").textContent = "Nowy projekt";
}
