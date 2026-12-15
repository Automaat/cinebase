"use strict";

function inTrip(asset) {
  return !state.trip || state.tripAssets.has(asset);
}
function tripDay(item) {
  return String(state.days[item.id] ?? "unknown");
}
function dayLabel(day, year = false) {
  if (day === "unknown") return "Bez daty";
  return new Date(Number(day) * 86400000).toLocaleDateString("pl-PL", {
    timeZone: "UTC",
    day: "numeric",
    month: "short",
    ...(year ? { year: "numeric" } : {}),
  });
}
function groupDays(items) {
  const groups = new Map();
  for (const item of items) {
    const day = tripDay(item);
    if (!groups.has(day)) groups.set(day, []);
    groups.get(day).push(item);
  }
  return [...groups].sort(([a], [b]) =>
    a === "unknown" ? 1 : b === "unknown" ? -1 : Number(a) - Number(b),
  );
}
function tripImage(item) {
  const img = new Image();
  img.alt = "";
  img.loading = "lazy";
  img.src = "/image/" + item.id + "?v=" + (item.revision || "");
  return img;
}
function cover(items) {
  const rank = (i) =>
    i.revision
      ? 150
      : (state.visuals[i.id]?.score || 0) +
        (state.visuals[i.id]?.framing === "panorama" ? 30 : 0);
  return items.reduce(
    (best, i) => (!best || rank(i) > rank(best) ? i : best),
    null,
  );
}
function tripCard(trip, items, days) {
  const card = element("article", ""),
    main = element("a", ""),
    copy = element("div", "");
  main.href = "#trip-" + trip.id;
  const hero = items.find((i) => i.id === trip.cover) || cover(items);
  if (hero) main.append(tripImage(hero));
  const videos = items.filter((i) => i.kind === "video").length;
  const dated = days.filter(([d]) => d !== "unknown");
  const period =
    dated.length > 1
      ? dayLabel(dated[0][0]) + " – " + dayLabel(dated.at(-1)[0], true)
      : dated.length
        ? dayLabel(dated[0][0], true)
        : "Bez daty";
  copy.append(
    element("small", period),
    element("h2", trip.name),
    element(
      "span",
      [
        "Dni: " + dated.length,
        "Filmy: " + videos,
        "Zdjęcia: " + (items.length - videos),
      ].join("  ·  "),
    ),
  );
  main.append(copy);
  card.append(main);
  const links = element("div", "");
  links.className = "tripDates";
  for (const [d, group] of days) {
    const a = element("a", dayLabel(d));
    a.href = main.hash + "/" + d;
    a.title = group.length + " materiałów";
    links.append(a);
  }
  card.append(links);
  return card;
}
function overview() {
  const owners = new Map(
    state.trips.flatMap((t) => t.collections.map((c) => [c, t.id])),
  );
  const groups = new Map(state.trips.map((t) => [t.id, []]));
  const loose = new Map();
  for (const i of state.archive) {
    const id = owners.get(i.collection);
    if (id) groups.get(id).push(i);
    else loose.set(i.collection, 1 + (loose.get(i.collection) || 0));
  }
  const trips = state.trips
    .map((t) => {
      const items = groups.get(t.id),
        days = groupDays(items);
      const last = days.filter(([d]) => d !== "unknown").at(-1)?.[0];
      return { t, items, days, last: Number(last ?? -Infinity) };
    })
    .sort((a, b) => b.last - a.last || b.t.id - a.t.id);
  $("tripList").replaceChildren(
    ...trips.map(({ t, items, days }) => tripCard(t, items, days)),
  );
  if (!trips.length)
    $("tripList").append(
      element(
        "p",
        "Połącz nagrania z kamer i zdjęcia z jednego wyjazdu. Pliki zostaną na swoim miejscu.",
      ),
    );
  $("tripInbox").hidden = !loose.size;
  $("tripLoose").replaceChildren(
    ...[...loose].map(([name, n]) =>
      action(name + " · " + n + "  +", () => editTrip(null, name)),
    ),
  );
}

function tripView() {
  const match = location.hash.match(
    /^#trip-(\d+)(?:\/(all|selects|boards|projects|unknown|-?\d+))?$/,
  );
  const trip = state.trips.find((t) => t.id === Number(match?.[1]));
  const changed = trip?.id !== state.trip?.id;
  const page = trip ? match[2] : location.hash.slice(1);
  state.trip = trip;
  state.home = !trip && !["library", "boards", "projects"].includes(page);
  state.saved = page === "boards";
  state.culling = !!trip && page === "selects";
  state.projects = page === "projects";
  state.items = trip
    ? state.archive.filter((i) => trip.collections.includes(i.collection))
    : state.archive;
  state.tripAssets = new Set(state.items.map((i) => i.id));
  const names = unique(state.items.map((i) => i.collection)).sort();
  state.scopeKey = JSON.stringify([trip?.id, trip?.version, names]);
  state.name = trip?.name || "Biblioteka";
  if (changed) {
    state.board = "Moja selekcja";
    state.focusDay = null;
    $("form").hidden = $("filterTray").hidden = true;
    $("exportsOnly").checked = false;
  }
  $("tripHome").hidden = !state.home;
  $("workspace").hidden = state.home;
  $("all").hidden = state.home;
  $("tripLibrary").hidden = state.home || state.culling || state.projects;
  $("cullPanel").hidden = !state.culling;
  $("projectPanel").hidden = !state.projects;
  $("tripEdit").hidden = !trip;
  $("newProject").hidden = !trip;
  $("selectTools").hidden = !state.culling && !state.saved;
  $("cullDay").hidden = !state.culling;
  $("cullOpen").hidden = !trip;
  if (state.home) overview();
  options(
    "source",
    ["Wszystkie źródła", ...names],
    changed ? "" : $("source").value,
  );
  $("source").options[0].value = "";
  const days = groupDays(state.items);
  const library = !state.saved && !state.culling && !state.projects;
  state.day = library && trip && days.some(([d]) => d === page) ? page : null;
  if (library) state.focusDay = state.day;
  const root = trip ? "#trip-" + trip.id + "/" : "#";
  $("workspaceName").textContent = state.name;
  const dated = days.filter(([d]) => d !== "unknown");
  const period =
    trip && dated.length
      ? (dated.length > 1 ? dayLabel(dated[0][0]) + " – " : "") +
        dayLabel(dated.at(-1)[0], true) +
        " · "
      : "";
  $("workspaceMeta").textContent =
    period +
    state.items.length +
    " " +
    { one: "plik", few: "pliki", many: "plików" }[
      new Intl.PluralRules("pl").select(state.items.length)
    ];
  const link = (id, p, active) => {
    $(id).href = root + p;
    if (active) $(id).setAttribute("aria-current", "page");
    else $(id).removeAttribute("aria-current");
  };
  link("mediaTab", trip ? state.focusDay || "all" : "library", library);
  link("selectTab", trip ? "selects" : "boards", state.saved || state.culling);
  link("projectTab", "projects", state.projects);
  link("cullOpen", "selects", state.culling);
  link("saved", "boards", state.saved);
  $("tripDays").replaceChildren(
    new Option("Całość", "all"),
    ...days.map(
      ([day]) => new Option(dayLabel(day), day, false, state.day === day),
    ),
  );
  $("tripDays").onchange = () => goTrips(root + $("tripDays").value);
}

function navigateTrips() {
  if (!state.archive) return;
  if ($("viewer").open) $("viewer").close();
  if ($("cullCompare").open) $("cullCompare").close();
  const before = state.trip?.id;
  const wasSaved = state.saved;
  if ($("projectMaker").open) $("projectMaker").close();
  clearTimeout(timer);
  tripView();
  if (
    activeProject &&
    (!state.projects || activeProject.trip !== state.trip?.id)
  ) {
    for (const desk of document.querySelectorAll("dialog[data-mode][open]"))
      desk.close();
  }
  updateBoards();
  state.limit = 40;
  if (before !== state.trip?.id || wasSaved !== state.saved || state.home)
    changeView(state.saved);
  else render();
}
function goTrips(hash) {
  if (location.hash === hash) navigateTrips();
  else location.hash = hash;
}
function editTrip(trip, source) {
  $("tripDialogTitle").textContent = trip
    ? "Ustawienia wyjazdu"
    : "Nowy wyjazd";
  $("tripName").value = trip?.name || "";
  $("tripProblem").textContent = "";
  const assigned = new Set(
    state.trips.filter((t) => t.id !== trip?.id).flatMap((t) => t.collections),
  );
  const sources = unique(
    [
      ...state.archive.map((i) => i.collection),
      ...(trip?.collections || []),
      state.watch,
    ].filter(Boolean),
  ).sort();
  const available = sources.filter((c) => !assigned.has(c));
  $("tripSources").replaceChildren(
    ...available.map((name) => {
      const row = element("label", "");
      const input = document.createElement("input");
      input.type = "checkbox";
      input.checked = trip ? trip.collections.includes(name) : name === source;
      input.value = name;
      const count = state.archive.filter((i) => i.collection === name).length;
      row.append(
        input,
        element("span", name),
        element("small", count || "Czeka na pliki"),
      );
      return row;
    }),
  );
  $("tripZone").replaceChildren(
    ...[...$("photoOffset").options].map((o) => new Option(o.text, o.value)),
  );
  $("tripZone").value = trip?.offset ?? discoverOffset(source || available[0]);
  $("tripSave").disabled = false;
  if (!available.length)
    $("tripProblem").textContent =
      "Brak wolnych źródeł. Możesz utworzyć pusty wyjazd i dodać materiały później.";
  $("tripForm").onsubmit = async (e) => {
    e.preventDefault();
    const collections = [...$("tripSources").querySelectorAll(":checked")].map(
      (c) => c.value,
    );
    const name = $("tripName").value.trim();
    if (!name) {
      $("tripProblem").textContent = "Wpisz nazwę wyjazdu.";
      return;
    }
    const hero = state.archive.find((i) => i.id === trip?.cover);
    $("tripSave").disabled = true;
    try {
      const answer = await api("trips", {
        ...trip,
        name,
        collections,
        offset: Number($("tripZone").value),
        cover: collections.includes(hero?.collection) ? hero.id : null,
      });
      $("tripDialog").close();
      await load();
      goTrips("#trip-" + answer.id);
    } catch {
      $("tripProblem").textContent =
        "Nie udało się zapisać. Odśwież bibliotekę i sprawdź przypisanie źródeł.";
    } finally {
      $("tripSave").disabled = false;
    }
  };
  $("tripDialog").showModal();
}
async function saveCover(i) {
  try {
    await api("trips", { ...state.trip, cover: i.id });
    $("viewer").close();
    await load();
    toast("Zapisano okładkę wyjazdu.");
  } catch {
    $("problem").textContent =
      "Nie udało się zmienić okładki. Odśwież bibliotekę.";
  }
}
function initTrips() {
  $("tripNew").onclick = () => editTrip(null);
  $("tripEdit").onclick = () => editTrip(state.trip);
  $("tripCancel").onclick = () => $("tripDialog").close();
  window.addEventListener("hashchange", navigateTrips);
}
