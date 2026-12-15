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
        "Wideo: " + videos,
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
    /^#trip-(\d+)(?:\/(all|selects|unknown|-?\d+))?$/,
  );
  const trip = state.trips.find((t) => t.id === Number(match?.[1]));
  const changed = trip?.id !== state.trip?.id;
  state.trip = trip;
  state.home = !trip && location.hash !== "#library";
  state.items = trip
    ? state.archive.filter((i) => trip.collections.includes(i.collection))
    : state.archive;
  state.tripAssets = new Set(state.items.map((i) => i.id));
  state.scopeKey = JSON.stringify([
    trip?.id,
    trip?.version,
    unique(state.items.map((i) => i.collection)).sort(),
  ]);
  const home = state.home && !state.saved;
  $("tripHome").hidden = !home;
  state.culling = !!trip && match[2] === "selects" && !state.saved;
  $("tripLibrary").hidden = home || state.culling;
  $("cullPanel").hidden = !state.culling;
  $("cullOpen").hidden = !trip || state.saved;
  if (trip) $("cullOpen").href = "#trip-" + trip.id + "/selects";
  $("tripEdit").hidden = !trip;
  if (home) overview();
  const names = unique(state.items.map((i) => i.collection)).sort();
  options(
    "source",
    ["Wszystkie źródła", ...names],
    changed ? "" : $("source").value,
  );
  $("source").options[0].value = "";
  state.name = trip?.name || "Biblioteka";
  if (changed) state.board = "Moja selekcja";
  state.day = null;
  $("tripDays").replaceChildren();
  if (!trip || !state.items.length) return;
  const days = groupDays(state.items);
  const selected = match[2] || days[0]?.[0];
  if (days.some(([d]) => d === selected)) state.day = selected;
  const all = element("a", "Cały wyjazd");
  all.href = "#trip-" + trip.id + "/all";
  if (!state.day) all.setAttribute("aria-current", "page");
  $("tripDays").append(all);
  for (const [d, items] of days) {
    const a = element("a", "");
    a.href = "#trip-" + trip.id + "/" + d;
    if (d === state.day) a.setAttribute("aria-current", "page");
    a.append(
      tripImage(cover(items)),
      element("span", dayLabel(d)),
      element("small", items.length),
    );
    $("tripDays").append(a);
  }
  const rail = $("tripDays"),
    active = rail.querySelector("[aria-current]");
  rail.hidden = state.saved;
  if (!state.saved && active)
    rail.scrollLeft =
      active.offsetLeft - rail.clientWidth / 2 + active.clientWidth / 2;
}

function navigateTrips() {
  if (!state.archive) return;
  if ($("viewer").open) $("viewer").close();
  if ($("cullCompare").open) $("cullCompare").close();
  const before = state.trip?.id;
  const browsing = !state.saved;
  state.saved = false;
  clearTimeout(timer);
  tripView();
  updateBoards();
  if (browsing && before && before === state.trip?.id) {
    state.limit = 40;
    render();
  } else changeView(false);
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
