"use strict";

// Keep private text in this tab only, independent of the lifetime of the editor.
const reviewDrafts = new Map();

function reviewTime(frame) {
  return [Math.floor(frame / 1800), Math.floor(frame / 30) % 60, frame % 30]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
}

// WebKit can finish an older seek last. Keep only the newest destination
// while the player decodes a frame, including a request to return to it.
function seekReviewFrame(video, target) {
  if (video.seeking) {
    video.onseeked = () => seekReviewFrame(video, target);
    return;
  }
  video.onseeked = null;
  if (video.currentTime !== target) video.currentTime = target;
}

function playbackFrames(shot) {
  return shot.speed?.length
    ? shot.speed.reduce((n, span) => n + span.output, 0)
    : shot.frames;
}

function reviewPlayer(container, versions, path, notes, preferences) {
  const pair = element("div", "");
  pair.className = "reviewPair";
  const tracks = versions.map((doc, i) => {
    const label = element("figure", "");
    const video = element("video", "");
    video.muted = i !== versions.length - 1;
    video.playsInline = true;
    video.preload = "auto";
    const name = "Wersja " + doc.version;
    label.append(element("figcaption", name), video);
    pair.append(label);
    return {
      video,
      name,
      base: path + "/" + doc.version,
      version: doc.version,
      frames: doc.plan.shots.reduce((n, s) => n + playbackFrames(s), 0),
    };
  });
  const master = tracks.reduce((a, b) => (a.frames > b.frames ? a : b));
  const seek = element("input", "");
  seek.type = "range";
  seek.min = seek.value = 0;
  seek.max = master.frames - 1;
  seek.setAttribute("aria-label", "Pozycja w klatkach");
  const time = element("output", reviewTime(0));
  const message = element("p", "Przygotowywanie kopii…");
  message.setAttribute("role", "status");
  let playing = false,
    animation,
    stopped = false;
  const play = action("Odtwórz", async () => {
    if (playing) return pause();
    if (+seek.value === +seek.max) position(0);
    playing = true;
    play.textContent = "Pauza";
    try {
      await Promise.all(
        tracks.map(({ video, frames }) => +seek.value < frames && video.play()),
      );
      if (playing) tick();
    } catch {
      pause();
      message.textContent = "Nie udało się odtworzyć kopii.";
    }
  });
  function pause() {
    const align = playing;
    playing = false;
    cancelAnimationFrame(animation);
    for (const { video } of tracks) video.pause();
    if (align) position(+seek.value);
    play.textContent = "Odtwórz";
  }
  function position(frame, follow = false) {
    seek.value = frame;
    time.textContent = reviewTime(+seek.value);
    for (const { video, frames } of tracks) {
      const target = Math.min(+seek.value, frames - 1) / 30;
      if (
        !follow ||
        (video !== master.video &&
          !video.seeking &&
          Math.abs(video.currentTime - target) > 0.08)
      )
        seekReviewFrame(video, target);
    }
  }
  function tick() {
    if (!playing) return;
    position(Math.floor(master.video.currentTime * 30), true);
    if (master.video.ended || master.video.paused) return pause();
    animation = requestAnimationFrame(tick);
  }
  seek.oninput = () => {
    pause();
    position(+seek.value);
  };
  const transport = element("div", "");
  const step = (delta) => {
    pause();
    position(+seek.value + delta);
  };
  transport.append(
    play,
    action("−1 kl.", () => step(-1)),
    time,
    action("+1 kl.", () => step(1)),
    seek,
  );
  if (tracks.length === 2) {
    const audio = action("Dźwięk · " + tracks[1].name, () => {
      pause();
      for (const t of tracks) {
        t.video.muted = !t.video.muted;
        if (!t.video.muted) audio.textContent = "Dźwięk · " + t.name;
      }
    });
    transport.append(audio);
  }
  container.append(message, pair);
  async function load() {
    for (const t of tracks) {
      const result = await api(t.base + "/review", {});
      if (stopped) return;
      t.video.onerror = () => {
        if (!stopped) message.textContent = "Nie udało się wczytać kopii.";
      };
      t.video.src = result.url;
    }
    message.textContent = "";
    container.append(transport);
    for (const [index, { base, name, frames, version }] of tracks.entries()) {
      const url = base + "/notes";
      const box = element("details", "");
      box.open = base === tracks.at(-1).base;
      const list = element("div", "");
      function show(saved) {
        list.replaceChildren(
          ...saved.map(([frame, text]) =>
            action(reviewTime(frame) + " · " + text, () => {
              pause();
              position(frame);
            }),
          ),
        );
      }
      const saved = await api(url);
      if (stopped) return;
      box.append(element("summary", name + " · Uwagi"), list);
      notes.attach(box, version, saved, show, pause, () =>
        Math.min(+seek.value, frames - 1),
      );
      box.append(action("Oceń ujęcie w tej klatce", () => {
        pause();
        preferences.focus(versions[index], Math.min(+seek.value, frames - 1));
      }));
      container.append(box);
    }
  }
  load().catch((e) => {
    if (!stopped)
      message.textContent =
        e.status === 429
          ? "Trwa inne renderowanie. Spróbuj ponownie."
          : "Sprawdź wersje, kopie źródeł, czcionki i ustawienia renderowania.";
  });
  return () => {
    stopped = true;
    pause();
    for (const { video } of tracks) {
      video.onseeked = null;
      video.removeAttribute("src");
      video.load();
    }
  };
}

function trimShot(plan, index, playbackCut) {
  const shot = plan.shots[index];
  if (!(playbackCut > 0 && playbackCut < playbackFrames(shot)))
    throw Error("Pozostaw przynajmniej jedną klatkę ujęcia.");
  // Narration uses playback frames. Camera sound and sound layers use source frames.
  const voice = plan.sound?.voice;
  if (voice) {
    const end = plan.shots
      .slice(0, index + 1)
      .reduce((n, s) => n + playbackFrames(s), 0);
    if (voice.at_frame >= end) voice.at_frame -= playbackCut;
    else if (voice.at_frame + voice.frames > end - playbackCut)
      throw Error("Przed skróceniem ujęcia przesuń kolidującą narrację.");
  }
  let length = playbackCut;
  if (shot.speed?.length) {
    let remaining = playbackFrames(shot) - playbackCut;
    shot.speed = shot.speed.flatMap((span) => {
      if (!remaining) return [];
      const output = Math.min(remaining, span.output);
      remaining -= output;
      return [
        { source: Math.ceil((span.source * output) / span.output), output },
      ];
    });
    length = shot.frames - shot.speed.reduce((n, span) => n + span.source, 0);
    if (!length) return;
  }
  const end = plan.shots.slice(0, index + 1).reduce((n, s) => n + s.frames, 0);
  const start = end - length;
  const fraction = (shot.frames - length - 1) / (shot.frames - 1);
  const truncate = (points) => {
    const count = Math.min(32, Math.max(1, shot.frames - length - 1));
    return Array.from({ length: count + 1 }, (_, i) => {
      const x = ((points.length - 1) * fraction * i) / count;
      const j = Math.floor(x);
      return points[j] + (points[j + 1] - points[j]) * (x - j);
    });
  };
  if (shot.pan?.length)
    shot.pan = truncate([shot.focus_x, ...shot.pan]).slice(1);
  if (shot.finish?.curve?.length)
    shot.finish.curve = truncate(shot.finish.curve);
  if (shot.zoom_to > 1) shot.zoom_to = 1 + (shot.zoom_to - 1) * fraction;
  shot.frames -= length;
  plan.audio = plan.audio.flatMap((event) => {
    const from = event.at_frame,
      to = from + event.frames;
    if (to <= start) return [event];
    if (from >= end) return [{ ...event, at_frame: from - length }];
    const pieces = [];
    if (from < start) pieces.push({ ...event, frames: start - from });
    if (to > end)
      pieces.push({
        ...event,
        at_frame: start,
        frames: to - end,
        start_ms: event.start_ms + Math.round(((end - from) * 1000) / 30),
      });
    return pieces;
  });
  if (plan.sound?.layers) {
    const shift = (frame) =>
      frame <= start ? frame : Math.max(start, frame - length);
    plan.sound.layers = plan.sound.layers.flatMap((layer) => {
      const at_frame = shift(layer.at_frame);
      const frames = shift(layer.at_frame + layer.frames) - at_frame;
      return frames ? [{ ...layer, at_frame, frames }] : [];
    });
  }
}

function instructionPatch(input, doc, version, source) {
  if (input.startsWith("{")) {
    const patch = JSON.parse(input);
    if (patch.version !== version || patch.source !== source)
      throw Error("Konflikt wersji lub źródeł.");
    return patch;
  }
  const plan = structuredClone(doc.plan);
  const caption = /^(tytuł|napis) (\d+):\s*(.+)$/iu.exec(input);
  const trim = /^skróć ujęcie (\d+) o (\d+) (s|kl)$/iu.exec(input);
  const gain = /^dźwięk (\d+):\s*([+-]?\d+) db$/iu.exec(input);
  if (caption && plan.shots[caption[2] - 1]) {
    plan.shots[caption[2] - 1][
      caption[1].toLowerCase() === "tytuł" ? "title" : "subtitle"
    ] = caption[3];
  } else if (trim && plan.shots[trim[1] - 1]) {
    trimShot(
      plan,
      trim[1] - 1,
      Number(trim[2]) * (trim[3].toLowerCase() === "s" ? 30 : 1),
    );
  } else if (gain && plan.audio[gain[1] - 1]) {
    plan.audio[gain[1] - 1].gain_db = Number(gain[2]);
  } else throw Error("Sprawdź polecenie i numer pozycji.");
  return { version, source, change: { plan } };
}

function reviewDiff(a, b) {
  const labels = {
    shots: "Ujęcia",
    audio: "Dźwięk",
    frames: "Liczba klatek",
    speed: "Tempo",
    source: "Klatki źródłowe",
    output: "Klatki odtwarzania",
    gain_db: "Głośność (dB)",
    title: "Tytuł",
    subtitle: "Napis",
    asset: "Materiał",
    start_ms: "Początek (ms)",
    at_frame: "Klatka",
    name: "Nazwa",
    route: "Trasa",
    font: "Krój pisma",
    kicker: "Dopisek",
    sound: "Obróbka dźwięku",
    exposure: "Ekspozycja",
    fade_out: "Wygaszenie",
  };
  const lines = [];
  function visit(before, after, label) {
    if (before === after) return;
    if (
      before &&
      after &&
      typeof before === "object" &&
      typeof after === "object"
    ) {
      for (const key of new Set([
        ...Object.keys(before),
        ...Object.keys(after),
      ]))
        visit(
          before[key],
          after[key],
          label +
            (Array.isArray(before)
              ? " " + (Number(key) + 1)
              : " · " + (labels[key] ?? key)),
        );
    } else
      lines.push(
        label +
          "   " +
          (JSON.stringify(before) ?? "—") +
          " → " +
          (JSON.stringify(after) ?? "—"),
      );
  }
  visit(a.plan, b.plan, "Plan");
  visit(a.opening, b.opening, "Czołówka");
  return lines.join("\n");
}

function reviewNotes(path, drafts, onNote) {
  const pending = element("section", "");
  const active = new Map();

  function form(version, pause, frame) {
    const form = element("section", "");
    const input = element("textarea", "");
    const label = element("p", "");
    input.autocomplete = "off";
    input.placeholder = "Prywatna uwaga do klatki";
    input.setAttribute("aria-label", "Wersja " + version + " · uwaga");
    input.maxLength = 500;
    input.onfocus = pause;
    function update() {
      const draft = drafts.notes.get(version);
      if (input.value !== (draft?.text ?? "")) input.value = draft?.text ?? "";
      label.textContent = draft
        ? "Wersja " +
          version +
          " · " +
          reviewTime(draft.frame) +
          " · niewysłana uwaga"
        : "";
      add.disabled = drafts.sending.has(version);
    }
    input.oninput = () => {
      if (input.value)
        drafts.notes.set(version, {
          frame: drafts.notes.get(version)?.frame ?? frame(),
          text: input.value,
        });
      else drafts.notes.delete(version);
      update();
    };
    const add = action("Dodaj uwagę", async () => {
      pause();
      const sent = drafts.notes.get(version);
      if (!sent?.text.trim()) return input.focus();
      if (drafts.sending.has(version)) return;
      drafts.sending.add(version);
      add.disabled = true;
      let saved;
      try {
        saved = await api(path + "/" + version + "/notes", sent);
        if (drafts.notes.get(version) === sent) drafts.notes.delete(version);
      } catch {
        toast("Nie zapisano uwagi.");
      } finally {
        drafts.sending.delete(version);
        drafts.refresh?.(version, saved);
      }
    });
    form.append(label, input, add);
    update();
    return { form, update };
  }
  function restore() {
    pending.replaceChildren();
    for (const [version, draft] of drafts.notes)
      if (!active.has(version))
        pending.append(
          form(
            version,
            () => {},
            () => draft.frame,
          ).form,
        );
  }
  drafts.refresh = (version, saved) => {
    const current = active.get(version);
    if (saved) {
      onNote(version);
      current?.show(saved);
    }
    current?.update();
    restore();
  };
  restore();
  return {
    pending,
    attach(box, version, saved, show, pause, frame) {
      if (saved.length) onNote(version);
      if (drafts.notes.has(version)) box.open = true;
      const editor = form(version, pause, frame);
      active.set(version, { show, update: editor.update });
      show(saved);
      box.append(editor.form);
      restore();
    },
    detach() {
      active.clear();
      restore();
    },
  };
}

function timelineReview(root, path, timeline, onNote, apply, preferences) {
  if (!reviewDrafts.has(path))
    reviewDrafts.set(path, { notes: new Map(), sending: new Set() });
  const drafts = reviewDrafts.get(path);
  const notes = reviewNotes(path, drafts, onNote);
  let doc, version, source, select;
  let stop,
    generation = 0,
    attempt = 0;
  const panel = element("section", "");
  function close() {
    ++generation;
    stop?.();
    panel.replaceChildren();
    notes.detach();
  }
  async function open(compare) {
    close();
    const id = generation;
    const versions = [doc];
    if (compare) {
      try {
        const prior = await api(path + "?version=" + select.value);
        if (id !== generation) return;
        if (!prior.draft.plan || prior.stale)
          return toast("Brak planu lub źródła zmienione.");
        versions.unshift(prior.draft);
      } catch {
        return toast("Nie udało się odczytać wersji.");
      }
    }
    stop = reviewPlayer(panel, versions, path, notes, preferences);
  }
  const buttons = element("div", "");
  buttons.append(action("Odtwórz i oceń", () => open(false)));
  const compare = action("Obok siebie", () => open(true));
  buttons.append(compare);
  const edit = element("details", "");
  const input = element("textarea", "");
  input.placeholder = "Polecenie lub poprawka JSON agenta";
  input.autocomplete = "off";
  input.value = drafts.instruction?.text ?? "";
  edit.open = !!input.value;
  input.oninput = () => {
    drafts.instruction = input.value ? { text: input.value } : null;
  };
  input.setAttribute("aria-label", input.placeholder);
  const result = element("section", "");
  result.setAttribute("aria-live", "polite");
  function clear() {
    ++attempt;
    result.replaceChildren();
  }
  edit.oninput = clear;
  async function preview(build, instruction) {
    clear();
    const id = attempt;
    try {
      const patch = build();
      const next = await api(path + "/preview", patch);
      if (id !== attempt) return;
      const diff = reviewDiff(doc, next);
      if (!diff) return (result.textContent = "Bez zmian");
      result.append(
        element("p", compareTimeline(doc, next)),
        element("pre", diff),
        action("Oceń propozycję agenta", () =>
          preferences.focus(doc, 0, editorialProposal(doc, next)),
        ),
        action("Zastosuj poprawkę", () =>
          apply(patch, () => {
            if (instruction && drafts.instruction === instruction) {
              drafts.instruction = null;
              input.value = "";
            }
          }),
        ),
      );
    } catch (e) {
      if (id === attempt)
        result.textContent =
          e.status === 409
            ? "Blokada ujęć lub dźwięku albo konflikt wersji."
            : e.status || e instanceof SyntaxError
              ? "Nieprawidłowa poprawka. Sprawdź plan i źródła."
              : e.message;
    }
  }
  edit.append(
    element("summary", "Popraw montaż"),
    element(
      "p",
      "Podaj jedno polecenie, np. „Napis 1: Poranek”, „Tytuł 2: Rejs”, „Skróć ujęcie 2 o 15 kl” lub „Dźwięk 1: -3 dB”. Skrócenie przesuwa też dźwięk.",
    ),
    input,
    element(
      "p",
      "Zmiana ustawień w edytorze tworzy nowy plan. Aby zachować poprawki, zablokuj wersję lub przywróć ją z historii.",
    ),
    action("Pokaż zmiany", () =>
      preview(
        () => instructionPatch(input.value.trim(), doc, version, source),
        drafts.instruction,
      ),
    ),
  );
  const art = element("details", "");
  art.append(element("summary", "Czołówka · tytuł lub mapa"));
  art.ontoggle = async () => {
    if (!art.open || art.children.length > 1) return;
    const info = element("p", "Wczytywanie…");
    art.append(info);
    const show = (opening) =>
      preview(() => ({ version, source, change: { opening } }));
    if (doc.opening) art.append(action("Usuń czołówkę", () => show(null)));
    try {
      const data = await api("graphics");
      if (!data.fonts.length) throw Error();
      const field = (tag, label, key) => {
        const node = element(tag, "");
        node.setAttribute("aria-label", label);
        node.placeholder = label;
        node.value = doc.opening?.[key] ?? "";
        art.append(node);
        return node;
      };
      const title = field("input", "Tytuł czołówki", "title");
      const kicker = field("input", "Dopisek", "kicker");
      const font = field("select", "Krój pisma", "font");
      for (const f of data.fonts) font.add(new Option(f.name, f.key));
      const route = field("select", "Trasa", "route");
      route.add(new Option("Bez mapy", ""));
      for (const r of data.routes) route.add(new Option(r.name, r.name));
      if (doc.opening) {
        font.value = doc.opening.font;
        route.value = doc.opening.route ?? "";
      }
      info.textContent =
        "Mapa pokazuje przebieg trasy. Wybierz wyłącznie trasę do udostępnienia.";
      art.append(
        action("Sprawdź czołówkę", () =>
          show({
            title: title.value,
            kicker: kicker.value,
            font: font.value,
            route: route.value || null,
          }),
        ),
      );
    } catch {
      info.textContent = "Skonfiguruj czcionki w Studio.";
    }
  };
  edit.append(art, result);
  root.append(buttons, panel, notes.pending, edit);
  return {
    update(versions) {
      // Autosave advances the draft, while open notes belong to the playing snapshots.
      ({ draft: doc, version, source } = timeline);
      select = versions;
      buttons.hidden = edit.hidden = !doc.plan || timeline.stale;
      compare.hidden = !select.length;
      clear();
    },
    close() {
      close();
      drafts.refresh = null;
      clear();
    },
  };
}
