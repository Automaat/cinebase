"use strict";

(() => {
  const panel = $("storyDesk"),
    video = $("storyPlayer"),
    make = $("storyMake");
  let stories = [],
    selected,
    scope,
    request,
    previewId,
    enabled = false,
    loading = false,
    history = { runs: [] },
    scanId = 0,
    planId = 0,
    checkId = 0,
    timer,
    linked;
  const item = (id) => state.items.find((i) => i.id === id);
  const seconds = (n) =>
    (n / 30).toLocaleString("pl-PL", { maximumFractionDigits: 1 }) + " s";
  function count(n, one, few, many) {
    if (n === 1) return "1 " + one;
    const plural =
      n % 10 >= 2 && n % 10 <= 4 && !(n % 100 >= 12 && n % 100 <= 14);
    return n + " " + (plural ? few : many);
  }
  const status = (text) => ($("storyStatus").textContent = text);
  const heading = (p, start) => p.lines.find((l) => l.start_ms === start).text;
  function image(src) {
    const img = new Image();
    img.alt = "";
    img.loading = "lazy";
    img.src = src;
    return img;
  }
  function section(saved) {
    $("storyLayout").hidden = saved;
    $("storyLibrary").hidden = !saved;
    $("storyBrowse").setAttribute("aria-pressed", !saved);
    $("storySaved").setAttribute("aria-pressed", saved);
    video.pause();
    panel.scrollTop = 0;
  }
  function controls() {
    const ready = history.runs.some((r) => r.id === previewId);
    make.textContent = ready
      ? "Porównaj gotowe wersje"
      : loading || history.busy
        ? "Trwa montaż…"
        : "Montuj wersje";
    $("agentStart").disabled =
      loading || !!history.busy || !$("agentGoal").value.trim();
    make.disabled = !previewId || (!ready && (loading || history.busy));
  }
  function versions(r, ready) {
    const grid = element("div", "");
    grid.className = "storyVariants";
    for (const v of r.cuts) {
      const card = element("article", "");
      const chosen = v.key === r.choice;
      card.classList.toggle("chosen", chosen);
      card.append(
        element("small", v.key.toUpperCase() + " · " + seconds(v.frames)),
        element("h3", v.label),
      );
      const strip = element("div", "");
      strip.className = "storyStrip";
      for (const s of v.shots) {
        const insert = ready
          ? null
          : selected.pitch.cutaways.find((c) => c.asset === s.asset);
        const thumb = image(
          insert ? "/moment/" + insert.moment : "/image/" + s.asset,
        );
        thumb.title = "#" + s.asset + " · " + clock(s.start_ms);
        strip.append(thumb);
      }
      card.append(
        strip,
        element(
          "p",
          count(v.quotes.length, "wypowiedź", "wypowiedzi", "wypowiedzi") +
            " · " +
            count(v.shots.length, "ujęcie", "ujęcia", "ujęć"),
        ),
      );
      if (r.agent) {
        const notes = element("details", "");
        notes.append(element("summary", "Źródła i kontrola obrazu"));
        for (const q of v.quotes) {
          const start = clock(q.start_ms);
          const end = clock(q.start_ms + (q.frames * 1000) / 30);
          notes.append(
            element("small", "#" + q.asset + " · " + start + " – " + end),
            element("p", q.text),
          );
        }
        const warnings = v.checks.warnings;
        if (v.checks.tracked)
          notes.append(
            element("p", "Ujęcia ze śledzeniem twarzy · " + v.checks.tracked),
          );
        if (v.checks.visual?.note)
          notes.append(
            element(
              "small",
              "Recenzja AI · " + v.checks.visual.samples + " klatek",
            ),
            element("p", v.checks.visual.note),
          );
        notes.append(element("small", "Próbki obrazu · " + v.checks.samples));
        notes.append(
          element(
            "p",
            warnings.length
              ? "Sprawdź ekspozycję lub ostrość w ujęciach " +
                  warnings.map((w) => w.shot).join(", ")
              : "Brak ostrzeżeń o jasności lub utracie detali.",
          ),
        );
        card.append(element("p", v.note), notes);
      }
      if (ready) {
        const play = action("Podgląd", () => showCuts(null, v.slug, r));
        play.className = "accent";
        const pick = action(chosen ? "✓ Wybrano" : "Wybierz", async () => {
          pick.disabled = true;
          try {
            await api("direction/" + r.id + "/choice", {
              key: chosen ? null : v.key,
            });
            await refresh();
          } catch {
            status("Nie udało się zapisać wyboru.");
            pick.disabled = false;
          }
        });
        pick.setAttribute("aria-pressed", chosen);
        card.append(play, pick);
      } else {
        const details = element("details", "");
        details.append(element("summary", "Wypowiedzi"));
        for (const t of v.quotes)
          details.append(element("p", heading(selected.pitch, t)));
        card.append(details);
      }
      grid.append(card);
    }
    return grid;
  }
  function library() {
    const root = $("storyLibrary");
    root.replaceChildren();
    $("storySaved").textContent = "Wersje · " + history.runs.length;
    const runs = [...history.runs].sort(
      (a, b) => Number(b.id === linked) - Number(a.id === linked),
    );
    if (!runs.length)
      root.append(
        element(
          "p",
          history.busy
            ? "Możesz zamknąć okno. Wersje pojawią się tutaj po zakończeniu montażu."
            : "Tu znajdziesz gotowe wersje do porównania.",
        ),
      );
    for (const r of runs) {
      const group = element("section", "");
      const href = element("a", "Link do porównania");
      href.href = "#story-" + r.id;
      group.append(
        element(
          "small",
          r.brief.scope.collection +
            " · " +
            new Date(r.created * 1000).toLocaleString("pl-PL"),
        ),
        element("h2", r.title),
        ...(r.agent && r.goal !== r.title
          ? [element("p", r.goal.slice(r.title.length).trim())]
          : []),
        versions(r, true),
        href,
      );
      root.append(group);
    }
    if (
      linked &&
      !runs.some((r) => r.id === linked) &&
      linked !== history.running &&
      linked !== history.failed
    )
      root.prepend(element("p", "Nie znaleziono tego montażu."));
  }
  async function refresh() {
    clearTimeout(timer);
    const id = ++checkId;
    try {
      const data = await api("direction/runs");
      if (id !== checkId || !panel.open) return;
      if (state.trip)
        data.runs = data.runs.filter((r) =>
          state.trip.collections.includes(r.brief.scope.collection),
        );
      if (activeProject)
        data.runs = data.runs.filter(
          (r) => r.brief.scope.project === activeProject.id,
        );
      history = data;
      library();
      controls();
      const phase = {
        writing: "Agent układa historię",
        rendering_draft: "Powstaje pierwszy montaż",
        revising: "Agent analizuje szkic i poprawia montaż",
        rendering_revision: "Powstaje druga wersja",
      }[data.stage];
      status(
        data.busy
          ? (phase || "Trwa montaż na Macu") + ". Możesz zamknąć okno."
          : data.failed
            ? "Ostatni montaż się nie udał. Sprawdź materiały i spróbuj ponownie."
            : "",
      );
      if (data.busy) timer = setTimeout(refresh, 3000);
    } catch {
      if (id === checkId) status("Nie udało się pobrać gotowych wersji.");
    }
  }
  function showLibrary(id) {
    linked = id;
    section(true);
    library();
    refresh();
  }
  function list() {
    const q = $("storyFilter").value.trim().toLowerCase();
    const matches = stories.filter(
      ({ pitch: p }) =>
        !q ||
        visualText(p.asset).toLowerCase().includes(q) ||
        p.lines.some((l) => l.text.toLowerCase().includes(q)),
    );
    $("storyCount").textContent =
      matches.length + " z " + stories.length + " · według dopasowania";
    $("storyList").replaceChildren(
      ...matches.map((story) => {
        const p = story.pitch;
        const btn = action("", () => {
          choose(story);
          if (matchMedia("(max-width:760px)").matches)
            $("storyDetail").scrollIntoView({ block: "start" });
        });
        const text = element("span", heading(p, p.hook));
        const info = element(
          "small",
          date(item(p.asset)) +
            " · " +
            p.lines.length +
            " wyp." +
            (p.photo ? " · JPEG" : ""),
        );
        const block = element("div", "");
        block.append(info, text);
        btn.append(image("/image/" + p.asset), block);
        btn.setAttribute("aria-pressed", story === selected);
        return btn;
      }),
    );
    if (!matches.length)
      $("storyList").append(
        element(
          "p",
          q
            ? "Brak pasujących słów."
            : "Potrzebne są wypowiedzi z transkrypcją oraz materiał na co najmniej dwa różne montaże.",
        ),
      );
  }
  const hook = () =>
    Number($("storyQuotes").querySelector("input:checked[type=radio]").value);
  function selection() {
    const p = selected.pitch;
    return {
      revision: selected.revision,
      brief: {
        scope,
        asset: p.asset,
        hook: hook(),
        focus: Number($("storyFocus").value),
        auto_frame: $("storyAuto").checked,
        cutaways: [
          ...$("storyImages").querySelectorAll("input:checked[data-clip]"),
        ].map((c) => Number(c.value)),
        photo: !!$("storyImages").querySelector("input:checked[data-photo]"),
        omit: [
          ...$("storyQuotes").querySelectorAll(
            "input[type=checkbox]:not(:checked)",
          ),
        ].map((c) => Number(c.value)),
      },
    };
  }
  async function plan(restore = false) {
    const n = ++planId;
    previewId = null;
    controls();
    const body = selection();
    const editor = { kind: "reel", brief: body.brief };
    if (restore !== true) editTimeline(editor);
    $("agentEnd").disabled = true;
    const p = selected.pitch;
    $("storyHeadline").textContent = heading(p, body.brief.hook);
    $("storyPlan").replaceChildren();
    if (!enabled) {
      $("storyPlan").textContent = "Brak konfiguracji renderowania na Macu.";
      return;
    }
    try {
      const data = await api("direction", body);
      if (n !== planId) return;
      if (restore !== true) editTimeline(editor, data.plan);
      const end = $("agentEnd");
      end.disabled = false;
      const prior = end.value;
      end.replaceChildren(
        new Option("Wybiera agent", ""),
        ...(data.endings || []).map(
          (q) =>
            new Option(
              "#" + q.asset + " · " + q.text,
              q.id,
              false,
              q.id === prior,
            ),
        ),
      );
      $("storyPlan").append(versions(data, false));
      request = body;
      previewId = data.id;
      controls();
    } catch (e) {
      if (n === planId)
        $("agentEnd").replaceChildren(new Option("Wybiera agent", ""));
      if (n === planId)
        $("storyPlan").textContent =
          e.status === 422
            ? "Za mało materiału. Dodaj wypowiedź, zdjęcie lub przebitkę."
            : e.status === 409
              ? "Materiały się zmieniły. Otwórz ponownie edytor rolki."
              : "Nie udało się przygotować planu.";
    }
  }
  function choose(story, saved, restoring = false) {
    selected = story;
    $("agentGoal").value = activeProject?.goal || "";
    $("agentEnd").replaceChildren();
    $("agentProblem").textContent = "";
    list();
    const p = story.pitch,
      src = item(p.asset);
    $("storyDetail").hidden = false;
    $("storyMeta").textContent = date(src) + " · " + label(src);
    const scene = $("storyScene"),
      view = state.visuals?.[p.asset];
    scene.hidden = !view;
    scene.replaceChildren();
    if (view) {
      scene.append(
        element(
          "small",
          "Obraz AI · " +
            view.score +
            "/100 · " +
            view.framing +
            " · " +
            view.motion,
        ),
        element("p", view.description),
      );
      const better = stories.find((s) => s.pitch.asset === view.preferred);
      if (better)
        scene.append(
          action("Zobacz lepszy dubel #" + view.preferred, () =>
            choose(better),
          ),
        );
    }
    $("storyAuto").checked = saved
      ? !!saved.auto_frame
      : !$("storyTracking").hidden;
    video.poster = "/image/" + p.asset;
    video.src = "/video/" + p.asset;
    const start = p.lines.some((l) => l.start_ms === saved?.hook)
      ? saved.hook
      : p.hook;
    video.currentTime = start / 1000;
    $("storyFocus").value = saved?.focus ?? 50;
    $("storyPosition").textContent = $("storyFocus").value + "%";
    crop();
    $("storyQuotes").replaceChildren(
      ...p.lines.map((l) => {
        const row = element("div", "");
        const radio = document.createElement("input"),
          keep = document.createElement("input");
        radio.type = "radio";
        radio.name = "storyHook";
        radio.setAttribute("aria-label", "Główny cytat " + clock(l.start_ms));
        radio.checked = l.start_ms === start;
        keep.type = "checkbox";
        keep.checked = radio.checked || !saved?.omit.includes(l.start_ms);
        keep.disabled = radio.checked;
        keep.setAttribute("aria-label", "Uwzględnij " + clock(l.start_ms));
        radio.value = keep.value = l.start_ms;
        radio.onchange = () => {
          for (const c of $("storyQuotes").querySelectorAll(
            "input[type=checkbox]",
          ))
            c.disabled = false;
          keep.checked = keep.disabled = true;
          video.currentTime = l.start_ms / 1000;
          plan();
        };
        keep.onchange = plan;
        const text = action(clock(l.start_ms) + "  " + l.text, () => {
          video.currentTime = l.start_ms / 1000;
          video.play().catch(() => {});
        });
        row.append(keep, radio, text);
        return row;
      }),
    );
    const images = $("storyImages");
    images.replaceChildren();
    for (const c of [...p.cutaways, ...(p.photo ? [p.photo] : [])]) {
      const card = element("label", "");
      const input = document.createElement("input");
      input.type = "checkbox";
      input.checked =
        !saved || (c.moment ? saved.cutaways.includes(c.asset) : saved.photo);
      input.value = c.asset;
      input.dataset[c.moment ? "clip" : "photo"] = "";
      input.onchange = plan;
      card.append(
        image(c.moment ? "/moment/" + c.moment : "/image/" + c.asset),
        input,
        element(
          "span",
          (c.label || "Finał JPEG") +
            " · " +
            (c.gap > 0 ? "+" : "") +
            Math.round(c.gap / 60) +
            " min",
        ),
      );
      card.title = visualText(c.asset);
      images.append(card);
    }
    $("storyVisuals").hidden = !images.children.length;
    plan(restoring);
  }
  async function discover(restore = false) {
    const id = ++scanId;
    ++planId;
    video.pause();
    previewId = null;
    stories = [];
    $("storyFilter").value = "";
    $("storyDetail").hidden = true;
    $("storyList").replaceChildren();
    $("storyCount").textContent = "Szukam historii…";
    scope = {
      ...projectScope(),
      collection: $("storySource").value,
      photos: $("storyStills").value,
      offset: Number($("storyZone").value),
    };
    if (!scope.collection) {
      $("storyCount").textContent = "Brak lokalnych nagrań.";
      return;
    }
    try {
      const data = await api("direction?" + new URLSearchParams(scope));
      if (id !== scanId) return;
      stories = data.stories;
      enabled = data.enabled;
      $("storyTracking").hidden = !data.tracking;
      $("agentPanel").hidden = !data.agent;
      const saved = restore === true && savedEditor()?.brief;
      if (stories.length) {
        const prior = stories.find((s) => s.pitch.asset === saved?.asset);
        choose(
          prior || stories[0],
          prior ? saved : undefined,
          restore === true,
        );
      } else list();
    } catch {
      if (id === scanId)
        $("storyCount").textContent = "Nie udało się odczytać materiałów.";
    }
  }
  function source(restore = false) {
    const c = $("storySource").value;
    $("storyZone").value = discoverOffset(c);
    $("storyStills").value = [...$("storyStills").options].some(
      (o) => o.value === c,
    )
      ? c
      : "";
    discover(restore);
  }
  function open(id) {
    if (!panel.open) {
      panel.showModal();
      linked = undefined;
      history = { runs: [], busy: history.busy };
      library();
      const videos = unique(
        projectItems()
          .filter((i) => state.playable.includes(i.id))
          .map((i) => i.collection),
      );
      const photos = unique(
        projectItems()
          .filter((i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path))
          .map((i) => i.collection),
      );
      options(
        "storySource",
        videos,
        videos.includes($("source").value)
          ? $("source").value
          : videos.find((c) => c.includes("pocket")) || videos[0],
      );
      $("storyZone").replaceChildren(
        ...[...$("photoOffset").options].map(
          (o) => new Option(o.text, o.value),
        ),
      );
      $("storyStills").replaceChildren(
        new Option("Bez zdjęć", ""),
        ...photos.map((c) => new Option(c, c)),
      );
      const saved = savedEditor()?.brief;
      if (saved) {
        $("storySource").value = saved.scope.collection;
        $("storyStills").value = saved.scope.photos;
        $("storyZone").value = saved.scope.offset;
        discover(true);
      } else source(!!activeProject?.timeline.draft.plan);
      $("storyOptions").open = false;
    }
    if (id) showLibrary(id);
    else {
      section(false);
      refresh();
    }
  }
  $("agentGoal").oninput = controls;
  $("agentStart").onclick = async () => {
    if ($("agentStart").disabled) return;
    const goal = $("agentGoal").value.trim();
    $("agentProblem").textContent = "";
    loading = true;
    controls();
    try {
      const data = await api("direction/agent", {
        ...selection(),
        goal,
        ending: $("agentEnd").value || null,
      });
      if (panel.open) {
        history.busy = data.status !== "ready";
        history.running = history.busy ? data.id : null;
        showLibrary(data.id);
      }
    } catch (e) {
      $("agentProblem").textContent =
        e.status === 422
          ? "Brakuje drugiego nagrania z wypowiedzią i czasem rejestracji. Wybierz inny cytat."
          : e.status === 409
            ? "Trwa montaż lub zmieniły się materiały. Otwórz ponownie edytor rolki."
            : "Nie udało się uruchomić lokalnego modelu.";
    } finally {
      loading = false;
      controls();
    }
  };
  make.onclick = async () => {
    if (!previewId || make.disabled) return;
    const id = previewId;
    if (history.runs.some((r) => r.id === id)) return showLibrary(id);
    loading = true;
    controls();
    try {
      await api("direction", { ...request, render: id });
      if (panel.open) {
        history.busy = true;
        showLibrary(id);
      }
    } catch (e) {
      status(
        e.status === 409
          ? "Trwa inny montaż lub zmienił się plan. Otwórz ponownie edytor rolki."
          : "Nie udało się uruchomić montażu.",
      );
    } finally {
      loading = false;
      controls();
    }
  };
  function crop() {
    const ratio = (9 * video.videoHeight) / (16 * video.videoWidth);
    const focus = Number($("storyFocus").value) / 100;
    const pos =
      ratio < 1
        ? Math.max(0, Math.min(1, (focus - ratio / 2) / (1 - ratio)))
        : 0.5;
    video.style.objectPosition = 100 * pos + "% center";
  }
  video.onloadedmetadata = crop;
  $("storyAuto").onchange = plan;
  $("storyFocus").oninput = (e) => {
    $("storyAuto").checked = false;
    ++planId;
    crop();
    $("storyPosition").textContent = e.target.value + "%";
    previewId = null;
    controls();
  };
  $("storyFocus").onchange = plan;
  $("storyFilter").oninput = list;
  $("storySource").onchange = source;
  $("storyStills").onchange = $("storyZone").onchange = discover;
  projectEditors.reel = () => open();
  $("storyClose").onclick = () => panel.close();
  $("storyBrowse").onclick = () => section(false);
  $("storySaved").onclick = () => showLibrary();
  panel.onclose = () => {
    ++planId;
    ++scanId;
    ++checkId;
    clearTimeout(timer);
    video.pause();
    video.removeAttribute("src");
    video.load();
  };
  function route() {
    const found = location.hash.match(/^#story-([a-f0-9]{64})$/);
    if (found || location.hash === "#stories") open(found?.[1]);
  }
  window.addEventListener("hashchange", route);
  if (state.items.length) route();
  else window.addEventListener("cinebase-loaded", route, { once: true });
})();
