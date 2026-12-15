"use strict";

(() => {
  const desk = $("vlogDesk"),
    chapters = $("vlogChapters"),
    make = $("vlogRender"),
    source = $("vlogSource"),
    photos = $("vlogPhotos"),
    offset = $("vlogOffset"),
    track = $("vlogTrack");
  const omit = new Set(),
    titles = new Map();
  let selected,
    sequence = 0,
    rendering = false,
    timer,
    ready = false;
  const message = (text) => ($("vlogMessage").textContent = text);
  const read = () => ({
    scope: {
      ...projectScope(),
      collection: source.value,
      photos: photos.value,
      offset: Number(offset.value),
    },
    title: $("vlogName").value.trim(),
    seconds: Number($("vlogLength").value),
    track: track.value || null,
    omit: [...omit],
    titles: Object.fromEntries(titles),
  });
  const stamp = (frame) => clock((frame * 1000) / 30);
  function exclude(asset) {
    omit.add(asset);
    plan();
  }
  function thumbnail(asset, alt) {
    const img = new Image();
    img.alt = alt;
    img.loading = "lazy";
    img.src = "/image/" + asset;
    return img;
  }
  function display(preview) {
    $("vlogTime").textContent =
      stamp(preview.frames) +
      " · " +
      preview.chapters.length +
      " rozdz. · " +
      preview.shots +
      " ujęć";
    chapters.replaceChildren(
      ...preview.chapters.map((c, index) => {
        const card = element("article", ""),
          header = element("div", ""),
          body = element("div", "");
        header.className = "vlogDay";
        const field = document.createElement("input");
        field.value = c.title;
        field.maxLength = 42;
        field.setAttribute("aria-label", "Tytuł rozdziału " + (index + 1));
        field.oninput = () => {
          ++sequence;
          titles.set(c.day, field.value.trim() || c.title);
          editTimeline({ kind: "vlog", ...read() });
          selected = null;
          make.disabled = true;
          message("Zatwierdź tytuł klawiszem Enter lub kliknij poza polem.");
        };
        field.onchange = () => {
          titles.set(c.day, field.value.trim() || c.title);
          plan();
        };
        field.onkeydown = (e) => {
          if (e.key === "Enter") field.blur();
        };
        field.onblur = () => {
          if (!selected && field.value === c.title) plan();
        };
        const date = new Date(c.day * 86400000).toLocaleDateString("pl-PL", {
          timeZone: "UTC",
          day: "numeric",
          month: "long",
        });
        body.append(
          element(
            "small",
            stamp(c.at) + "   /   " + date + "   /   " + stamp(c.frames),
          ),
          field,
        );
        header.append(thumbnail(c.cover, ""), body);
        const review = element("details", "");
        review.append(element("summary", "Wypowiedzi · " + c.quotes.length));
        for (const q of c.quotes) {
          const row = element("div", "");
          row.append(
            element(
              "small",
              stamp(q.at) + " · #" + q.asset + " · " + clock(q.start_ms),
            ),
            element("p", q.text),
            action("Pomiń nagranie", () => exclude(q.asset)),
          );
          review.append(row);
        }
        card.append(header, review);
        if (c.photo) {
          const photo = element("div", "");
          photo.className = "vlogStill";
          photo.append(
            thumbnail(c.photo, "Zdjęcie z tego dnia"),
            element("small", "JPEG · #" + c.photo),
            action("Pomiń zdjęcie", () => exclude(c.photo)),
          );
          card.append(photo);
        }
        return card;
      }),
    );
  }
  async function plan(restore = false) {
    clearTimeout(timer);
    const id = ++sequence;
    selected = null;
    make.disabled = true;
    $("vlogReset").hidden = !omit.size;
    const body = read();
    const editor = { kind: "vlog", ...body };
    if (restore !== true && body.scope.collection) editTimeline(editor);
    if (!body.scope.collection || !body.title) {
      message("Wybierz nagrania i wpisz tytuł.");
      return;
    }
    message("Dobieram wypowiedzi i przebitki…");
    try {
      const data = await api("vlog", body);
      if (id !== sequence) return;
      if (restore !== true) editTimeline(editor, data.plan);
      display(data);
      selected = { ...body, render: data.id };
      make.disabled = rendering;
      message(
        rendering
          ? "Trwa montaż. Gotowy film znajdziesz w Projektach."
          : "Zmień tytuły rozdziałów lub pomiń nagranie, żeby przeliczyć plan.",
      );
    } catch (e) {
      if (id !== sequence) return;
      chapters.replaceChildren();
      $("vlogTime").textContent = "";
      message(
        e.status === 422
          ? "Za mało wypowiedzi. Potrzeba co najmniej dwóch dni i minuty filmu."
          : e.status === 400
            ? "Sprawdź tytuł i dostępność muzyki."
            : "Nie udało się przygotować planu.",
      );
    }
  }
  function reset() {
    omit.clear();
    titles.clear();
    offset.value = discoverOffset(source.value);
    const choices = [...photos.options].map((o) => o.value);
    photos.value =
      choices.find(
        (c) =>
          c &&
          state.items.some(
            (i) =>
              i.collection === c &&
              i.revision &&
              (state.trip || c.split("-")[0] === source.value.split("-")[0]),
          ),
      ) || (choices.includes(source.value) ? source.value : "");
  }
  async function open() {
    if (!desk.open) desk.showModal();
    const saved = savedEditor();
    const opening = ++sequence;
    const key = JSON.stringify([
      state.scopeKey,
      activeProject?.id,
      activeProject?.version,
    ]);
    if (activeProject || ready !== key) {
      selected = null;
      make.disabled = true;
      chapters.replaceChildren();
      $("vlogTime").textContent = "";
      const videos = unique(
        projectItems()
          .filter((i) => i.kind === "video" && state.playable.includes(i.id))
          .map((i) => i.collection),
      );
      const stills = unique(
        projectItems()
          .filter((i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path))
          .map((i) => i.collection),
      );
      options(
        "vlogSource",
        videos,
        videos.includes($("source").value)
          ? $("source").value
          : videos.find((c) => c.includes("pocket")) || videos[0],
      );
      photos.replaceChildren(
        new Option("Bez zdjęć", ""),
        ...stills.map((c) => new Option(c, c)),
      );
      offset.replaceChildren(
        ...[...$("photoOffset").options].map(
          (o) => new Option(o.text, o.value),
        ),
      );
      $("vlogName").value =
        activeProject?.title ||
        (state.name === "Biblioteka" ? "Dziennik podróży" : state.name);
      reset();
      if (activeProject) $("vlogLength").value = 300;
      if (saved) {
        source.value = saved.scope.collection;
        photos.value = saved.scope.photos;
        offset.value = saved.scope.offset;
        $("vlogName").value = saved.title;
        $("vlogLength").value = saved.seconds;
        for (const id of saved.omit) omit.add(id);
        for (const [day, title] of Object.entries(saved.titles))
          titles.set(Number(day), title);
      }
      ready = key;
    }
    const before = activeProject ? saved?.track : track.value;
    const tracks = await api("music").catch(() => []);
    if (!desk.open || sequence !== opening) return;
    track.replaceChildren(
      new Option("Tylko głos", ""),
      ...tracks.map((t) => new Option(t, t)),
    );
    if (tracks.includes(before)) track.value = before;
    plan(!!saved || !!activeProject?.timeline.draft.plan);
  }
  source.onchange = () => {
    reset();
    plan();
  };
  for (const field of [photos, offset, track, $("vlogLength")])
    field.onchange = plan;
  $("vlogName").oninput = () => {
    if (source.value) editTimeline({ kind: "vlog", ...read() });
    ++sequence;
    selected = null;
    make.disabled = true;
    clearTimeout(timer);
    timer = setTimeout(plan, 350);
  };
  $("vlogReset").onclick = () => {
    omit.clear();
    plan();
  };
  make.onclick = async () => {
    if (!selected || rendering) return;
    const request = selected;
    rendering = make.disabled = true;
    message("Trwa montaż. Możesz zamknąć okno i wrócić do Projektów.");
    try {
      const job = await api("vlog", request);
      await waitForEdit(job);
      if (desk.open && selected?.render === job.id) {
        desk.close();
        await showCuts(null, job.id);
      } else toast("Vlog jest gotowy w Projektach.");
    } catch (e) {
      message(
        e.status === 409
          ? "Plan uległ zmianie lub trwa inny render. Otwórz plan ponownie."
          : "Render nie powiódł się. Sprawdź dostępność materiałów.",
      );
    } finally {
      rendering = false;
      make.disabled = !selected;
    }
  };
  projectEditors.vlog = open;
  desk.addEventListener("close", () => {
    clearTimeout(timer);
    ++sequence;
  });
  $("vlogClose").onclick = () => desk.close();
  function route() {
    if (location.hash === "#vlog") open();
  }
  window.addEventListener("hashchange", route);
  if (state.items.length) route();
  else window.addEventListener("cinebase-loaded", route, { once: true });
})();
