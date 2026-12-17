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
    ["Trasa i animacja", a.route, b.route],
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
    ["Szablon otwarcia", a.remotion, b.remotion],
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

function compareSequencePhotos(a, b) {
  const file = (item) => item.path.split("/").pop();
  return file(a).localeCompare(file(b), "pl", { numeric: true }) ||
    a.path.localeCompare(b.path, "pl", { numeric: true }) || a.id - b.id;
}

function speechControls(plan, save) {
  const panel = element("details", "");
  panel.className = "timing";
  const cleanup = plan.sound?.cleanup ?? "off";
  const mode = element("select", "");
  mode.setAttribute("aria-label", "Odszumianie mowy AI");
  mode.add(new Option("Automatyczne", "auto"));
  mode.add(new Option("Wyłączone", "off"));
  mode.add(new Option("Ręczne", "manual"));
  mode.value = cleanup.strength ? "manual" : cleanup;
  const label = element("label", "Siła (%)");
  const value = element("input", "");
  value.type = "number";
  value.min = 1;
  value.max = 100;
  value.value = cleanup.strength ?? 75;
  label.append(value);
  mode.onchange = () => {
    label.hidden = value.disabled = mode.value !== "manual";
    value.required = !value.disabled;
  };
  mode.onchange();
  const apply = action("Zapisz w historii", () => {
    if (!value.reportValidity()) return;
    const updated = structuredClone(plan);
    updated.sound ??= {};
    updated.sound.cleanup = mode.value === "manual" ? { strength: Number(value.value) } : mode.value;
    save(updated);
  });
  apply.type = "button";
  panel.append(element("summary", "Odszumianie mowy AI · " +
    (cleanup.strength ? cleanup.strength + "%" : mode.selectedOptions[0].text)), mode, label, apply);
  return panel;
}

function timingControls(project, doc, save) {
  const panel = element("details", "");
  panel.className = "timing";
  panel.append(element("summary", "Tempo i film poklatkowy"));
  const plan = doc.plan || { version: 1, name: project.title, shots: [], audio: [] };
  const items = state.items.filter((i) => project.assets.includes(i.id));
  const media = new Map(items.map((i) => [i.id, i]));
  const name = (i) => "#" + i.id + " · " + i.path.split("/").pop();
  const number = (label, value, max = 18000) => {
    const field = element("label", label);
    const input = element("input", "");
    input.type = "number";
    input.inputMode = "numeric";
    input.min = 1;
    input.max = max;
    input.required = true;
    input.value = value;
    field.append(input);
    return field;
  };
  const menu = (label) => {
    const select = element("select", "");
    select.setAttribute("aria-label", label);
    return select;
  };
  const submit = (text, run) => {
    const button = action(text, () => {
      const bad = panel.querySelector("input:invalid");
      if (bad) return bad.reportValidity();
      run();
    });
    button.type = "button";
    return button;
  };
  const append = (shots) => {
    if (shots.length + plan.shots.length > 200)
      return toast("Plan może zawierać do 200 ujęć.");
    save({ ...plan, shots: [...plan.shots, ...shots] });
  };
  const video = menu("Wybierz ujęcie lub nagranie");
  plan.shots.forEach((s, i) => {
    const item = media.get(s.asset);
    if (item?.kind === "video")
      video.add(new Option("Ujęcie " + (i + 1) + " · " + name(item), i));
  });
  for (const i of items.filter((i) => i.kind === "video" && i.duration >= 34))
    video.add(new Option("Dodaj · " + name(i), "new-" + i.id));
  if (video.length) {
    const editor = element("section", "");
    panel.append(video, editor);
    video.onchange = () => {
      const adding = video.value.startsWith("new-");
      const asset = Number(video.value.slice(4));
      const shot = adding
        ? { asset, frames: Math.min(18000, Math.floor(media.get(asset).duration * 30 / 1000)), start_ms: 0 }
        : plan.shots[Number(video.value)];
      const total = shot.frames;
      const spans = element("section", "");
      const message = element("p", "");
      function row(source, output) {
        const part = element("div", "");
        const remove = action("Usuń", () => { part.remove(); update(); });
        remove.type = "button";
        part.append(number("Źródło", source), number("Wynik", output), remove);
        spans.append(part);
      }
      const read = () => Array.from(spans.children, (part) => {
        const [source, output] = part.querySelectorAll("input");
        return { source: source.valueAsNumber, output: output.valueAsNumber };
      });
      function update() {
        const parts = read();
        const used = parts.reduce((n, s) => n + s.source, 0);
        const result = parts.reduce((n, s) => n + s.output, 0);
        message.textContent = "Klatki źródła " + used + " / " + total +
          " · wynik " + result + " kl. (" + (result / 30).toFixed(2) + " s)";
        apply.disabled = !parts.length || parts.length > 16 ||
          (adding ? used > total : used !== total) || result > 18000 ||
          parts.some((s) => !(s.source <= s.output * 32 && s.output <= s.source * 8));
      }
      const apply = submit(adding ? "Dodaj na końcu bez dźwięku" : "Zapisz tempo", () => {
        const speed = read();
        const frames = speed.reduce((n, s) => n + s.source, 0);
        const next = { ...shot, frames, speed: speed.every((s) => s.source === s.output) ? [] : speed };
        if (adding) return append([next]);
        const shots = plan.shots.slice();
        shots[Number(video.value)] = next;
        save({ ...plan, shots });
      });
      const presets = element("div", "");
      for (const rate of [0.5, 1, 2, 8, 32]) {
        const button = action(rate + "×", () => {
          spans.replaceChildren();
          row(total, Math.ceil(total / rate));
          update();
        });
        button.type = "button";
        presets.append(button);
      }
      const split = action("Podziel ostatni odcinek", () => {
        const parts = read();
        const last = parts.at(-1);
        if (!last) row(total, total);
        else if (parts.length < 16 && last.source >= 2) {
          const a = Math.floor(last.source / 2);
          const b = Math.max(1, Math.floor(last.output / 2));
          spans.lastChild.remove();
          row(a, b);
          row(last.source - a, Math.max(1, last.output - b));
        }
        update();
      });
      split.type = "button";
      editor.replaceChildren(
        element("p", "Wpisz długości odcinków w klatkach (30 kl./s). Tempo ⅛–32× zmienia też wysokość dźwięku."),
        presets, spans, split, message, apply,
      );
      if (shot.speed?.length) shot.speed.forEach((s) => row(s.source, s.output));
      else row(total, adding ? Math.ceil(total / 8) : total);
      spans.oninput = update;
      update();
    };
    video.onchange();
  }
  const photos = items.filter((i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path))
    .sort(compareSequencePhotos);
  if (photos.length) {
    const still = menu("Wybierz JPEG");
    for (const item of photos) still.add(new Option(name(item), item.id));
    const order = element("ol", "");
    const duration = number("Klatki na zdjęcie", 1, 300);
    const add = (asset) => {
      if (order.children.length + plan.shots.length >= 200) return;
      const li = element("li", name(media.get(asset)) + " ");
      li.dataset.asset = asset;
      const remove = action("Usuń", () => li.remove());
      remove.type = "button";
      li.append(remove);
      order.append(li);
    };
    const choose = action("Dodaj zdjęcie", () => add(Number(still.value)));
    const all = action("Wszystkie wg nazwy", () => {
      if (photos.length + plan.shots.length > 200) return toast("Wybierz mniej zdjęć. Limit to 200 ujęć.");
      order.replaceChildren();
      photos.forEach((i) => add(i.id));
    });
    choose.type = all.type = "button";
    panel.append(element("h4", "Sekwencja JPEG"), still, choose, all, order, duration,
      submit("Dołącz sekwencję", () => {
        if (!order.children.length) return toast("Dodaj zdjęcia w kolejności odtwarzania.");
        const frames = duration.querySelector("input").valueAsNumber;
        append(Array.from(order.children, (li) => ({
          asset: Number(li.dataset.asset), frames, start_ms: 0, fit: true,
        })));
      }),
    );
  }
  return panel;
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
  const timing = element("section", "");
  const openings = element("section", "");
  openings.className = "openings";
  let unmount;
  bar.append(status, controls, comparison, openings, review, timing, contents);
  desk.querySelector(".projectContext").after(bar);
  const timeline = { ...data, edit, flush };
  const annotated = new Map(data.annotated);
  const route =
    project.kind === "album"
      ? null
      : routeEditor(timeline, (route) => write({ route }, true));
  if (route) bar.after(route);
  let timer,
    pending,
    busy = 0,
    conflict = false;
  let reopening = false;
  const preferences = editorialPreferences(review, project, timeline);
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
    preferences,
  );
  function show() {
    const doc = timeline.draft;
    unmount?.();
    unmount = null;
    openings.replaceChildren();
    const locked = doc.locks.length > 0;
    status.textContent = timeline.stale
      ? "Źródła zmienione · zachowano poprzednią wersję"
      : (locked ? "Blokada · " : "") +
        (doc.version ? "Zapisano · wersja " + doc.version : "Szkic") +
        " · Historia";
    if (timeline.stale) bar.open = true;
    controls.replaceChildren();
    comparison.textContent = "";
    timing.replaceChildren();
    if (!timeline.stale && project.kind !== "album" && !locked)
      timing.append(timingControls(project, doc, (plan) => write({ plan }, true)));
    contents.hidden = !doc.plan;
    if (doc.plan) {
      const { shots, audio, name } = doc.plan;
      if (!timeline.stale && !locked && (audio.some(a => a.speech) || doc.plan.sound?.voice))
        timing.append(speechControls(doc.plan, plan => write({ plan }, true)));
      const list = element("ol", "");
      if (!timeline.stale) {
        const preview = action("Montuj zapisaną wersję", async () => {
          if (busy || pending || conflict) return toast("Sprawdź zapis szkicu.");
          preview.disabled = true;
          comparison.textContent = "Montuję zapisaną wersję…";
          try {
            const job = await api(path + "/render", { source: timeline.source, version: timeline.version });
            await waitForEdit(job);
            if (!preview.isConnected || timeline.draft !== doc) return;
            desk.close();
            showCuts(null, job.id);
          } catch (e) {
            comparison.textContent = e.status === 503
              ? "Renderer niedostępny. Sprawdź Node i konfigurację Remotion."
              : e.status === 409
              ? "Projekt zmieniony lub trwa montaż. Otwórz ponownie."
              : "Montaż nie powiódł się. Sprawdź pliki i ustawienia napisów.";
          } finally {
            preview.disabled = false;
          }
        });
        preview.type = "button";
        controls.append(preview);
        if (doc.remotion) {
          const { composition, start, end } = doc.remotion.design;
          controls.append(element("span", composition + " · " + start + "–" + end + " kl."));
          if (!locked) controls.append(action("Usuń szablon", () => write({ remotion: null }, true)));
        }
        if (!locked && ["reel", "photo"].includes(project.kind)) {
          const revision = { version: timeline.version, source: timeline.source };
          const compare = action("Porównaj otwarcia", async () => {
            if (doc.opening || doc.route?.animation) {
              comparison.textContent = "Najpierw usuń czołówkę lub animację trasy w nowej wersji.";
              return;
            }
            if (unmount) {
              unmount();
              unmount = null;
              compare.textContent = "Porównaj otwarcia";
              return;
            }
            compare.disabled = true;
            comparison.textContent = "Wczytuję szablony…";
            try {
              const { mount } = await import("/openings.js");
              if (!compare.isConnected || timeline.draft !== doc) return;
              comparison.textContent = "";
              unmount = mount(openings, {
                selected: doc.remotion?.design,
                shots: shots.length,
                preview: (design) => api("v1/projects/" + project.id + "/openings", { revision, design }),
                background: () => api(path + "/" + doc.version + "/review", {}),
                save: (remotion) => {
                  if (timeline.draft !== doc || busy || conflict || pending)
                    return toast("Sprawdź zapis szkicu.");
                  write({ remotion }, true);
                },
              });
              compare.textContent = "Zamknij porównanie";
            } catch {
              comparison.textContent = "Szablony niedostępne. Uruchom mise run remotion-setup na komputerze.";
            } finally {
              compare.disabled = false;
            }
          });
          compare.type = "button";
          controls.append(compare);
        }
      }
      for (const s of shots) {
        const range =
          clock(s.start_ms) +
          " – " +
          clock(s.start_ms + (s.frames * 1000) / 30);
        list.append(
          element(
            "li",
            ["#" + s.asset, range, s.speed?.length ? "→ " + s.speed.reduce((n, p) => n + p.output, 0) + " kl." : "", s.title, s.subtitle]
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
    preferences.update();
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
          ? timeline.draft.remotion
            ? "Konflikt · otwórz projekt ponownie. Przed zmianą ujęć lub napisów usuń powiązany szablon."
            : "Konflikt · zamknij i otwórz projekt ponownie"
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
      unmount?.();
      preferences.close();
      flush();
      bar.remove();
      route?.remove();
    },
    { once: true },
  );
  return timeline;
}

window.addEventListener("pagehide", () => activeProject?.timeline?.flush());
