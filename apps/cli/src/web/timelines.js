"use strict";

let timelineWrites = Promise.resolve();

function savedEditor() {
  const timeline = activeProject?.timeline;
  return timeline && !timeline.stale ? timeline.draft.editor : null;
}

function editTimeline(editor, plan = null) {
  activeProject?.timeline?.edit(structuredClone({ editor, plan }));
}

function compareTimeline(a, b) {
  const sections = [
    ["Ujęcia i napisy", a.plan?.shots, b.plan?.shots],
    ["Dźwięk", a.plan?.audio, b.plan?.audio],
    ["Obróbka dźwięku", a.plan?.sound, b.plan?.sound],
    ["Slajdy", a.editor?.slides, b.editor?.slides],
    ["Rozdziały", a.editor?.titles, b.editor?.titles],
    ["Pominięcia", a.editor?.omit, b.editor?.omit],
    ["Ustawienia", a.editor, b.editor],
    ["Blokady", a.locks, b.locks],
    ["Źródła", a.source, b.source],
    ["Nazwa", a.plan?.name, b.plan?.name],
    ["Czołówka", a.opening, b.opening],
  ];
  const changes = sections
    .filter(([, x, y]) => JSON.stringify(x) !== JSON.stringify(y))
    .map(([name, x, y]) =>
      Array.isArray(x) && Array.isArray(y)
        ? name +
          " (" +
          (x.length === y.length
            ? "pozycje " +
              x
                .flatMap((v, i) =>
                  JSON.stringify(v) === JSON.stringify(y[i]) ? [] : [i + 1],
                )
                .join(", ")
            : x.length + " → " + y.length) +
          ")"
        : name,
    );
  return changes.length ? "Zmiany: " + changes.join(", ") : "Bez zmian";
}

function openTimeline(project, desk, data) {
  const path = "projects/" + project.id + "/timeline";
  const bar = element("details", "");
  bar.className = "timelineHistory";
  const status = element("summary", "");
  status.setAttribute("aria-live", "polite");
  const controls = element("div", "");
  const comparison = element("p", "");
  const contents = element("details", "");
  const review = element("section", "");
  review.className = "timelineReview";
  bar.append(status, controls, comparison, review, contents);
  desk.querySelector(".projectContext").after(bar);
  const timeline = { ...data, edit, flush };
  const annotated = new Map(data.annotated);
  let timer,
    pending,
    busy = 0,
    conflict = false;
  let reopening = false;
  const player = timelineReview(
    review,
    path,
    timeline,
    (version) => {
      if (!annotated.has(version))
        annotated.set(
          version,
          timeline.history.find(([v]) => v === version)?.[1],
        );
    },
    (patch, submitted) => {
      if (
        timeline.version !== patch.version ||
        timeline.source !== patch.source
      )
        return toast("Wersja zmieniona. Ponów podgląd.");
      write(patch.change, true, submitted);
    },
  );
  function show() {
    const doc = timeline.draft;
    const locked = doc.locks.length > 0;
    status.textContent = timeline.stale
      ? "Źródła zmienione · zachowano poprzednią wersję"
      : (locked ? "Blokada · " : "") +
        (doc.version ? "Zapisano · wersja " + doc.version : "Szkic") +
        " · Historia";
    if (timeline.stale) bar.open = true;
    controls.replaceChildren();
    comparison.textContent = "";
    contents.hidden = !doc.plan;
    if (doc.plan) {
      const { shots, audio, name } = doc.plan;
      const list = element("ol", "");
      for (const s of shots) {
        const range =
          clock(s.start_ms) +
          " – " +
          clock(s.start_ms + (s.frames * 1000) / 30);
        list.append(
          element(
            "li",
            ["#" + s.asset, range, s.title, s.subtitle]
              .filter(Boolean)
              .join(" · "),
          ),
        );
      }
      contents.replaceChildren(
        element(
          "summary",
          name + " · Ujęcia " + shots.length + " · Dźwięk " + audio.length,
        ),
        list,
      );
    }
    const select = element("select", "");
    select.setAttribute("aria-label", "Porównaj z zapisaną wersją");
    const versions = new Map([...annotated, ...timeline.history]);
    versions.delete(doc.version);
    for (const [v, date] of [...versions].sort(([a], [b]) => b - a)) {
      select.add(
        new Option(
          "Wersja " +
            v +
            (annotated.has(v) ? " · Uwagi" : "") +
            (date ? " · " + new Date(date * 1000).toLocaleString("pl-PL") : ""),
          v,
        ),
      );
    }
    const restore = (v) => write({ restore: v }, true);
    if (select.length && !timeline.stale) {
      if (doc.undo && !locked)
        controls.append(action("Cofnij", () => restore(doc.undo)));
      controls.append(
        select,
        action("Porównaj", async () => {
          const v = select.value;
          try {
            const prior = await api(path + "?version=" + v);
            if (select.isConnected && select.value === v) {
              comparison.textContent = compareTimeline(prior.draft, doc);
              if (annotated.has(Number(v))) {
                const notes = await api(path + "/" + v + "/notes");
                if (select.isConnected && select.value === v)
                  for (const [frame, text] of notes)
                    comparison.append(
                      element("span", " · " + reviewTime(frame) + " " + text),
                    );
              }
            }
          } catch {
            comparison.textContent = "Nie udało się odczytać wersji.";
          }
        }),
      );
      if (!locked)
        controls.append(
          action("Przywróć", async () => {
            const version = Number(select.value);
            try {
              const prior = await api(path + "?version=" + version);
              if (!select.isConnected || Number(select.value) !== version)
                return;
              if (prior.draft.source !== timeline.source) {
                comparison.textContent =
                  "Ta wersja używa innych źródeł. Możesz ją tylko porównać.";
                return;
              }
              restore(version);
            } catch {
              comparison.textContent = "Nie udało się odczytać wersji.";
            }
          }),
        );
      select.onchange = () => (comparison.textContent = "");
    }
    controls.append(
      action(locked ? "Odblokuj" : "Zablokuj", () =>
        write({ locks: locked ? [] : ["editor", "shots", "audio"] }, true),
      ),
    );
    player.update(select);
    if (timeline.stale && !locked)
      controls.append(action("Zacznij nowy szkic", () => write("reset", true)));
  }
  function edit(value) {
    if (reopening || conflict || timeline.stale || !desk.open) return;
    if (timeline.draft.locks.includes("editor")) {
      status.textContent = "Blokada · zmiany nie zostaną zapisane";
      return;
    }
    pending = value;
    status.textContent = "Zapisywanie…";
    clearTimeout(timer);
    timer = setTimeout(flush, 400);
  }
  function flush() {
    clearTimeout(timer);
    if (pending) {
      const edit = pending;
      pending = null;
      write({ edit });
    }
    return timelineWrites;
  }
  function write(change, reopen = false, submitted) {
    if (conflict || (reopen && (pending || busy))) {
      if (!conflict)
        status.textContent = "Poczekaj na zapis i spróbuj ponownie.";
      return;
    }
    ++busy;
    reopening = reopen;
    timelineWrites = timelineWrites.then(async () => {
      try {
        if (conflict) return;
        const doc = await api(path, {
          version: timeline.version,
          source: timeline.source,
          change,
        });
        timeline.draft = doc;
        submitted?.();
        project.version = timeline.version = doc.version;
        timeline.history.unshift([doc.version, Date.now() / 1000]);
        timeline.history.length = Math.min(30, timeline.history.length);
        if (!pending) show();
        if (reopen && desk.open && activeProject?.timeline === timeline) {
          desk.addEventListener("close", () => editProject(project), {
            once: true,
          });
          desk.close();
        }
      } catch (e) {
        conflict = e.status === 409;
        status.textContent = conflict
          ? "Konflikt · zamknij i otwórz projekt ponownie"
          : "Nie zapisano · sprawdź materiały i połączenie";
        if (!bar.isConnected) toast(status.textContent);
      } finally {
        reopening = false;
        --busy;
      }
    });
  }
  show();
  desk.addEventListener(
    "close",
    () => {
      player.close();
      flush();
      bar.remove();
    },
    { once: true },
  );
  return timeline;
}

window.addEventListener("pagehide", () => activeProject?.timeline?.flush());
