"use strict";

function routeChart(route) {
  const box = element("section", "");
  const points = route.segments.flat();
  const first = points[0].utc_ms,
    last = points.at(-1).utc_ms;
  const span = (data) => [Math.min(...data), Math.max(...data)];
  const [west, east] = span(points.map((p) => p.x));
  const [south, north] = span(points.map((p) => p.y));
  const scale = Math.min(
    440 / Math.max(1, east - west),
    170 / Math.max(1, north - south),
  );
  function graph(label, height, project) {
    const canvas = element("canvas", label);
    canvas.setAttribute("role", "img");
    canvas.setAttribute("aria-label", label);
    canvas.width = 960;
    canvas.height = height * 2;
    const c = canvas.getContext("2d");
    c.scale(2, 2);
    c.lineWidth = 3;
    c.lineCap = c.lineJoin = "round";
    c.strokeStyle = "#ffca78";
    c.beginPath();
    for (const segment of route.segments) {
      let start = true;
      for (const p of segment) {
        const xy = project(p);
        if (xy) {
          if (start) c.moveTo(...xy);
          c.lineTo(...xy);
        }
        start = !xy;
      }
    }
    c.stroke();
    box.append(element("p", label), canvas);
  }
  const time = (ms) =>
    new Date(ms).toLocaleString("pl-PL", { timeZone: "UTC" });
  graph(
    "Trasa · odcinki: " + route.segments.length + " · siatka ok. 100 m",
    200,
    (p) => [
      240 + (p.x - (east + west) / 2) * scale,
      100 - (p.y - (north + south) / 2) * scale,
    ],
  );
  const heights = points.flatMap((p) =>
    p.elevation == null ? [] : [p.elevation],
  );
  if (heights.length) {
    const [min, max] = span(heights);
    graph("Profil wysokości · " + min + "–" + max + " m n.p.m.", 86, (p) =>
      p.elevation == null
        ? null
        : [
            10 + ((p.utc_ms - first) * 460) / (last - first),
            75 - ((p.elevation - min) * 64) / Math.max(1, max - min),
          ],
    );
  } else box.append(element("p", "Brak danych o wysokości."));
  box.append(
    element(
      "p",
      time(first) +
        " – " +
        time(last) +
        " UTC · korekta: " +
        route.correction_s +
        " s",
    ),
  );
  return box;
}

function routeEditor(timeline, save) {
  const panel = element("details", "");
  panel.className = "timelineHistory routeEditor";
  const saved = timeline.draft.route;
  const title = saved?.animation
    ? "Animacja 3D · od " + saved.animation.at_frame / 30 + " s"
    : saved
      ? "Trasa · profil wysokości"
      : "Dodaj trasę GPX lub TCX";
  const chart = element("section", "");
  panel.append(element("summary", title), chart);
  if (saved) chart.append(routeChart(saved));
  if (
    timeline.stale ||
    timeline.draft.locks.some((l) => l === "editor" || l === "shots")
  ) {
    panel.append(
      element(
        "p",
        timeline.stale
          ? "Źródła zmienione. Film powstanie bez animacji trasy."
          : "Edycja trasy jest zablokowana.",
      ),
    );
    return panel;
  }

  const fields = element("div", "");
  function input(parent, name, type, value, min, max) {
    const label = element("label", name);
    const field = element("input", "");
    field.type = type;
    if (type === "number") {
      Object.assign(field, { required: true, min, max, value });
    }
    label.append(field);
    parent.append(label);
    return field;
  }
  const file = input(fields, "Plik z zegarka lub GPS", "file");
  file.accept = ".gpx,.tcx";
  const correction = input(
    fields,
    "Korekta zegara (s)",
    "number",
    0,
    -86400,
    86400,
  );
  const start = input(
    fields,
    "Ukryj początek (s)",
    "number",
    60,
    0,
    4294967295,
  );
  const end = input(fields, "Ukryj koniec (s)", "number", 60, 0, 4294967295);
  const hide = input(fields, "Ukryj zakresy (s od startu)", "text");
  hide.placeholder = "np. 120-180, 400-450";
  const note = element("p", "");
  note.setAttribute("role", "status");
  let candidate = saved,
    revision = 0;
  const settings = element("div", "");
  const enabled = input(settings, "Animacja 3D w filmie", "checkbox");
  enabled.checked = !!saved?.animation;
  const at = input(
    settings,
    "Od sekundy filmu",
    "number",
    (saved?.animation?.at_frame ?? 0) / 30,
    0,
    599,
  );
  const duration = input(
    settings,
    "Czas animacji (s)",
    "number",
    (saved?.animation?.frames ?? 180) / 30,
    1,
    30,
  );
  const commit = action("Zapisz trasę", () => {
    if (!candidate) return;
    if (enabled.checked && (!at.reportValidity() || !duration.reportValidity()))
      return;
    const animation = enabled.checked
      ? { at_frame: at.valueAsNumber * 30, frames: duration.valueAsNumber * 30 }
      : null;
    const frames =
      timeline.draft.plan?.shots.reduce((n, shot) => n + shot.frames, 0) ??
      18000;
    if (
      animation &&
      (animation.at_frame >= frames ||
        animation.at_frame + animation.frames > 18000)
    ) {
      note.textContent =
        "Wybierz początek w obrębie filmu i koniec do 10 minut.";
      return;
    }
    save({ ...candidate, animation });
  });
  function update() {
    commit.disabled = !candidate;
    at.disabled = duration.disabled = !enabled.checked;
  }
  enabled.onchange = update;
  fields.oninput = () => {
    ++revision;
    candidate = null;
    chart.replaceChildren();
    note.textContent = "Sprawdź podgląd przed zapisaniem zmian.";
    update();
  };
  const preview = action("Sprawdź trasę", async () => {
    const current = ++revision;
    const source = file.files[0];
    if (!source || source.size > 12 * 1024 * 1024) {
      note.textContent = "Wybierz plik GPX lub TCX do 12 MiB.";
      return;
    }
    if (![correction, start, end].every((field) => field.reportValidity()))
      return;
    if (
      hide.value.trim() &&
      !/^\s*\d+\s*-\s*\d+(\s*,\s*\d+\s*-\s*\d+)*\s*$/.test(hide.value)
    ) {
      note.textContent = "Podaj zakresy w sekundach, np. 120-180, 400-450.";
      return;
    }
    note.textContent = "Wczytywanie…";
    try {
      const options = {
        trim_start_s: start.valueAsNumber,
        trim_end_s: end.valueAsNumber,
        correction_s: correction.valueAsNumber,
        hide_s: hide.value.trim()
          ? hide.value.split(",").map((s) => s.split("-").map(Number))
          : [],
      };
      const xml = new TextDecoder("utf-8", { fatal: true }).decode(
        await source.arrayBuffer(),
      );
      if (current !== revision || !panel.isConnected) return;
      const data = await api("routes", { ...options, xml });
      if (current !== revision || !panel.isConnected) return;
      chart.replaceChildren(routeChart(data));
      candidate = data;
      note.textContent = "Podgląd · sprawdź, czy ukryto wrażliwe miejsca.";
      update();
    } catch {
      if (current === revision)
        note.textContent =
          "Nie można wczytać trasy. Sprawdź format, czas i zakresy przycięcia. Potrzeba co najmniej dwóch kolejnych punktów.";
    }
  });
  const buttons = element("div", "");
  buttons.append(commit);
  if (saved) buttons.append(action("Usuń z osi czasu", () => save(null)));
  panel.append(
    element(
      "p",
      "Plik trafia tylko do Twojego Studio. Przycięcie liczy się od pierwszej i ostatniej pozycji GPS. Dla każdego przyciętego końca ukrywamy też punkty w promieniu 100 m. Historia zachowuje przybliżony kształt i czas trasy. Aby zmienić przycięcie, wczytaj plik ponownie.",
    ),
    fields,
    preview,
    note,
    settings,
    buttons,
  );
  update();
  return panel;
}
