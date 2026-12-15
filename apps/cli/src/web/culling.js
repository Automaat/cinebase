"use strict";

const cullNames = {
  highlight: "Wyróżnione",
  best: "Najlepszy dubel",
  keeper: "Zachowaj",
  reject: "Do odrzucenia",
  alternative: "Alternatywa",
  duplicate: "Duplikat",
  audio_only: "Tylko dźwięk",
  review: "Do sprawdzenia",
};
const culling = { rows: [], trip: null, tab: "top", limit: 24 };
const effective = (r) =>
  r.decision ?? (r.preferred && r.flag === "best" ? "alternative" : r.flag);
const isTop = (r) =>
  effective(r) === "highlight" || (r.highlight && effective(r) === r.flag);
const cullTime = (ms) =>
  clock(ms) +
  "." +
  String(ms % 1000)
    .padStart(3, "0")
    .slice(0, 2);
const rangeLabel = (r) => cullTime(r.start_ms) + " – " + cullTime(r.end_ms);

function initCulls() {
  $("cullFilter").replaceChildren(
    new Option("Każda ocena", ""),
    ...Object.entries(cullNames).map(([k, v]) => new Option(v, k)),
  );
  $("cullFilter").onchange = () => {
    culling.limit = 24;
    drawCulls();
  };
  $("cullDay").onchange = () => {
    state.focusDay = $("cullDay").value || null;
    $("mediaTab").href =
      "#trip-" + state.trip.id + "/" + (state.focusDay || "all");
    culling.limit = 24;
    drawCulls();
  };
  $("cullMore").onclick = () => {
    culling.limit += 24;
    drawCulls();
  };
  $("cullClose").onclick = () => $("cullCompare").close();
  $("cullCompare").onclose = () => {
    $("cullPairs").replaceChildren();
  };
}
async function loadCulls(request) {
  const trip = state.trip;
  if (culling.trip !== trip.id) {
    culling.trip = trip.id;
    $("cullFilter").value = "";
    $("cullFilter").hidden = $("cullExport").hidden = true;
    culling.tab = "top";
    culling.limit = 24;
    $("cullGrid").replaceChildren();
    $("cullTabs").replaceChildren();
    $("cullCount").textContent = "";
    $("cullDay").replaceChildren();
    $("cullStatus").textContent = "Wczytuję propozycje…";
  }
  try {
    const rows = await api("culls/" + trip.id);
    if (request !== sequence || !state.culling) return;
    const items = new Map(
      state.items.filter((i) => i.kind === "video").map((i) => [i.id, i]),
    );
    culling.rows = rows
      .filter((r) => items.has(r.asset))
      .map((r) => ({ ...r, item: items.get(r.asset) }));
    culling.rows.sort((a, b) => b.score - a.score || a.asset - b.asset);
    const day = state.focusDay || "";
    $("cullDay").replaceChildren(
      new Option("Całość", ""),
      ...groupDays([...items.values()]).map(
        ([d]) => new Option(dayLabel(d), d, false, day === d),
      ),
    );
    $("cullCount").textContent =
      "Nagrania · " + rows.length + " / " + items.size;
    if (!culling.rows.some(isTop) && culling.tab === "top") culling.tab = "all";
    drawCulls();
  } catch {
    if (request === sequence)
      $("cullStatus").textContent =
        "Nie udało się wczytać selekcji. Odśwież stronę.";
  }
}

function drawCulls() {
  const groups = new Map();
  for (const row of culling.rows) {
    if (!groups.has(row.group)) groups.set(row.group, []);
    const g = groups.get(row.group);
    if (row.group === row.asset) g.unshift(row);
    else g.push(row);
  }
  const day = $("cullDay").value;
  const rows = culling.rows.filter((r) => !day || tripDay(r.item) === day);
  const tabs = [
    ["top", "Wyróżnione", rows.filter(isTop)],
    [
      "pairs",
      "Duble",
      [...groups.values()]
        .filter(
          (g) =>
            g.length > 1 && (!day || g.some((r) => tripDay(r.item) === day)),
        )
        .map((g) => g[0]),
    ],
    [
      "check",
      "Do sprawdzenia",
      rows.filter(
        (r) =>
          !r.decision &&
          ["reject", "review", "audio_only", "duplicate"].includes(
            effective(r),
          ),
      ),
    ],
    ["mine", "Moje decyzje", rows.filter((r) => r.decision)],
    ["all", "Wszystko", rows],
  ];
  $("cullTabs").replaceChildren(
    ...tabs.map(([key, title, list]) => {
      const b = action(title + " · " + list.length, () => {
        culling.tab = key;
        culling.limit = 24;
        drawCulls();
      });
      b.setAttribute("aria-pressed", key === culling.tab);
      b.dataset.tab = key;
      return b;
    }),
  );
  const filter = $("cullFilter");
  filter.hidden = culling.tab !== "all";
  const shown = tabs
    .find(([key]) => key === culling.tab)[2]
    .filter(
      (r) =>
        filter.hidden ||
        !filter.value ||
        effective(r) === filter.value ||
        (filter.value === "highlight" && isTop(r)),
    );
  $("cullExport").hidden = !shown.length || culling.tab !== "top";
  $("cullExport").onclick = () =>
    exportSelection(
      shown.map((r) => ({ ...entry(r.item, r).pick, board: "Selekcja AI" })),
    );
  const hints = {
    top: "Najmocniejsze fragmenty wyjazdu. Otwórz kadr, żeby przyciąć lub dodać do selekcji.",
    pairs:
      "Porównaj podobne kadry i powtórzone wypowiedzi. Na początku każdej grupy jest propozycja AI.",
    check:
      "Sprawdź krótkie klipy, obraz i wypowiedzi. Odrzucenie nie usuwa pliku.",
    mine: "Twoje decyzje mają pierwszeństwo. Cofnij je, żeby przywrócić ocenę AI.",
    all: "Jeden proponowany fragment na film. Kliknij kadr, żeby sprawdzić resztę nagrania.",
  };
  $("cullStatus").textContent = shown.length
    ? hints[culling.tab]
    : culling.rows.length
      ? "Brak ujęć w tej kategorii."
      : "Brak przeanalizowanych filmów w tym wyjeździe.";
  const page = shown.slice(0, culling.limit);
  visible = page.map((r) => entry(r.item, r));
  $("cullGrid").replaceChildren(
    ...page.map((r, n) => cullCard(r, groups.get(r.group), n)),
  );
  $("cullMore").hidden = shown.length <= culling.limit;
}

function cullCard(r, group, n) {
  const card = element("article", "");
  const button = action("", () => openItem(n));
  button.className = "cullFrame";
  button.setAttribute("aria-label", "Otwórz fragment " + label(r.item));
  const img = new Image();
  img.loading = "lazy";
  img.alt = "";
  img.src = "/moment/" + r.moment;
  img.onerror = () => {
    img.onerror = null;
    img.src = "/image/" + r.asset;
  };
  const badge = element(
    "strong",
    (r.decision ? "✓ " : "") + cullNames[effective(r)],
  );
  badge.dataset.flag = effective(r);
  button.append(img, badge, element("span", rangeLabel(r)));
  const body = element("div", "");
  body.className = "cullBody";
  const line = element("div", "");
  line.className = "cullLine";
  line.append(
    element("b", label(r.item) + " · " + dayLabel(tripDay(r.item))),
    element("small", r.score + "/100"),
  );
  body.append(
    line,
    element(
      "p",
      (r.preferred && r.flag === "best" && !r.decision
        ? "Inny dubel został wyróżniony"
        : r.reason) + (r.scene ? " · " + r.scene : ""),
    ),
  );
  if (r.quote) body.append(element("blockquote", r.quote));
  if (group.length > 1) {
    const compare = action("Porównaj ujęcia · " + group.length, () =>
      compareCulls(group),
    );
    compare.className = "compareTakes";
    body.append(compare);
  }
  body.append(cullControls(r));
  card.append(button, body);
  return card;
}

function cullControls(r) {
  const controls = element("div", "");
  controls.className = "cullControls";
  const menu = element("select", "");
  menu.setAttribute("aria-label", "Decyzja dla " + label(r.item));
  menu.add(new Option("Zmień ocenę", ""));
  for (const [key, name] of [
    ["highlight", "Wyróżnij"],
    ["keeper", "Zachowaj"],
    ["audio_only", "Tylko dźwięk"],
    ["reject", "Odrzuć"],
  ]) {
    menu.add(new Option(name, key));
  }
  menu.onchange = () => {
    if (menu.value) decideCull(r, menu.value, controls);
    menu.value = "";
  };
  const review = r.flag === "review";
  const approve = action(
    r.decision ? "Cofnij" : review ? "Zachowaj" : "Zatwierdź",
    () =>
      decideCull(r, r.decision ? null : review ? "keeper" : r.flag, controls),
  );
  if (r.decision) approve.title = "Cofnij · " + cullNames[r.decision];
  controls.append(approve, menu);
  return controls;
}

async function decideCull(r, decision, controls) {
  const trip = culling.trip;
  const comparing = $("cullCompare").open;
  const status = $(comparing ? "cullNote" : "cullStatus");
  for (const el of controls.children) el.disabled = true;
  try {
    await api("culls", { trip, asset: r.asset, version: r.version, decision });
    if (!state.culling || trip !== state.trip.id) return;
    r.decision = decision;
    r.version++;
    const peers = culling.rows.filter((c) => c.group === r.group);
    const chosen = peers
      .filter((c) => c.decision === "highlight")
      .sort((a, b) => b.asset - a.asset)[0];
    for (const c of peers)
      c.preferred = chosen && chosen !== c ? chosen.asset : null;
    drawCulls();
    if (comparing) {
      controls.parentElement.querySelector("small").textContent =
        rangeLabel(r) +
        " · " +
        (r.decision ? "✓ " : "") +
        cullNames[effective(r)];
      controls.replaceWith(cullControls(r));
    }
    status.textContent =
      label(r.item) +
      " · " +
      (decision ? "Zapisano. " + cullNames[decision] : "Przywrócono ocenę AI.");
  } catch (e) {
    for (const el of controls.children) el.disabled = false;
    status.textContent =
      e.status === 409
        ? "Decyzja zmieniła się na innym urządzeniu. Odśwież stronę."
        : "Nie udało się zapisać decyzji.";
  }
}

function compareCulls(group) {
  const root = $("cullPairs");
  $("cullNote").textContent =
    "Odtwórz fragmenty kolejno i wybierz, które zachować.";
  root.replaceChildren(
    ...group.map((r, n) => {
      const card = element("section", "");
      const video = document.createElement("video");
      video.playsInline = true;
      video.controls = true;
      video.preload = "none";
      video.poster = "/moment/" + r.moment;
      video.onplay = () => {
        for (const other of root.querySelectorAll("video"))
          if (other !== video) other.pause();
      };
      let bounded = false;
      video.ontimeupdate = () => {
        if (bounded && video.currentTime >= r.end_ms / 1000) {
          video.pause();
          bounded = false;
        }
      };
      const play = action("Odtwórz fragment", () => {
        bounded = true;
        video.currentTime = r.start_ms / 1000;
        video
          .play()
          .catch(
            () => ($("cullNote").textContent = "Nie można odtworzyć podglądu."),
          );
      });
      if (state.playable.includes(r.asset)) video.src = "/video/" + r.asset;
      else play.disabled = true;
      card.append(
        element(
          "b",
          (n === 0 ? "Wybór AI · " : "") +
            label(r.item) +
            " · " +
            r.score +
            "/100",
        ),
        video,
        element(
          "small",
          rangeLabel(r) +
            " · " +
            (r.decision ? "✓ " : "") +
            cullNames[effective(r)],
        ),
        play,
      );
      if (r.quote) card.append(element("blockquote", r.quote));
      card.append(cullControls(r));
      return card;
    }),
  );
  $("cullCompare").showModal();
  $("cullCompare").scrollTop = 0;
}
