"use strict";

const editorialChoices = {
  shot: [
    "Ujęcie",
    { video: "Film", photo: "Zdjęcie", angle: "Zmiana perspektywy", reveal: "Odsłonięcie zdjęcia" },
  ],
  pace: ["Tempo", { short: "Poniżej 2 s", medium: "Od 2 do 5 s", long: "Powyżej 5 s" }],
  transition: ["Przejście", { cut: "Cięcie", fade: "Wygaszenie" }],
  type: ["Typografia", { small: "Napisy poniżej 72 px", large: "Napisy od 72 px" }],
  music: [
    "Muzyka",
    { ambient: "Tylko dźwięk miejsca", calm: "Spokojny podkład", beat: "Mocny rytm" },
  ],
  agent: [
    "Zmiana agenta",
    {
      text: "Tytuł lub napis",
      trim: "Długość ujęcia",
      audio: "Dźwięk",
      picture: "Obraz lub kolejność",
    },
  ],
};

function editorialCategories(doc) {
  return Object.fromEntries(
    Object.entries(editorialChoices)
      .filter(([key]) => doc.plan || (key !== "pace" && key !== "transition"))
      .map(([key, [title]]) => [key, title]),
  );
}

function editorialShots(doc, items) {
  const sources = new Map(items.map((item) => [item.id, item]));
  const shots = doc.plan?.shots ?? doc.editor?.slides ?? [];
  let frame = 0;
  return shots.map((s, i) => {
    const current = sources.get(s.asset);
    const previous = sources.get(shots[i - 1]?.asset);
    const angle =
      current?.kind === "video" &&
      previous?.kind === "video" &&
      current.collection !== previous.collection;
    const length = doc.plan ? playbackFrames(s) : 0;
    const start = frame;
    frame += length;
    return {
      start,
      role: i === 0 ? "first" : i === shots.length - 1 ? "last" : "middle",
      shot: s.reveal
        ? "reveal"
        : angle
          ? "angle"
          : (current?.kind ?? (doc.plan ? "video" : "photo")),
      pace: length < 60 ? "short" : length <= 150 ? "medium" : "long",
      transition: s.fade_out ? "fade" : "cut",
    };
  });
}

function editorialProposal(a, b) {
  const index = a.plan.shots.findIndex(
    (shot, i) => JSON.stringify(shot) !== JSON.stringify(b.plan.shots[i]),
  );
  // An appended shot has no position in the saved version being rated.
  if (index < 0 && b.plan.shots.length > a.plan.shots.length)
    return { index: a.plan.shots.length - 1, choice: "picture" };
  const before = a.plan.shots[index],
    after = b.plan.shots[index];
  let choice = "picture";
  if (index < 0 && JSON.stringify(a.opening) !== JSON.stringify(b.opening)) choice = "text";
  else if (index < 0) choice = "audio";
  else if (after && before.asset === after.asset) {
    if (before.title !== after.title || before.subtitle !== after.subtitle) choice = "text";
    else if (playbackFrames(before) !== playbackFrames(after)) choice = "trim";
  }
  return { index: Math.max(0, index), choice };
}

function editorialProfile() {
  return { revision: 0, enabled: false, projects: {} };
}

function editorialChange(profile, id, operation, vote) {
  const project = profile.projects[id];
  switch (operation) {
    case "include":
      if (!profile.enabled && Object.keys(profile.projects).length) return false;
      profile.projects[id] ??= [];
      profile.enabled = true;
      break;
    case "exclude":
      delete profile.projects[id];
      if (!Object.keys(profile.projects).length) profile.enabled = false;
      break;
    case "pause":
      profile.enabled = false;
      break;
    case "resume":
      profile.enabled = true;
      break;
    case "reset":
      profile.projects = {};
      profile.enabled = false;
      break;
    case "undo":
      if (project?.length) project.pop();
      break;
    case "rate": {
      if (!profile.enabled || !project) return false;
      const { version, index, kind, role, category, choice, accepted } = vote;
      const latest = project.findLast(
        (v) =>
          v.version === version &&
          v.index === index &&
          v.category === category &&
          v.choice === choice,
      );
      if (latest?.accepted === accepted) return false;
      project.push({ version, index, kind, role, category, choice, accepted });
      break;
    }
    default:
      return false;
  }
  profile.revision++;
  return true;
}

function editorialRank(profile, id, context) {
  if (!profile.enabled || !profile.projects[id]) return [];
  const scores = new Map();
  for (const [project, history] of Object.entries(profile.projects)) {
    const seen = new Set();
    for (let i = history.length - 1; i >= 0; i--) {
      const v = history[i];
      if (v.category !== context.category) continue;
      const key = [v.version, v.index, v.choice].join("/");
      if (seen.has(key)) continue;
      seen.add(key);
      const entry = scores.get(v.choice) ?? {
        choice: v.choice,
        score: 0,
        yes: 0,
        no: 0,
        format: 0,
        position: 0,
      };
      const sign = v.accepted ? 1 : -1;
      entry[v.accepted ? "yes" : "no"]++;
      if (v.kind === context.kind) entry.format += sign;
      if (v.role === context.role) entry.position += sign;
      entry.score = entry.yes - entry.no + entry.format + entry.position;
      const similarity = Number(v.kind === context.kind) + Number(v.role === context.role);
      if (v.accepted && similarity > (entry.similarity ?? -1)) {
        entry.similarity = similarity;
        entry.example = "#" + project + " · wersja " + v.version + " · poz. " + (v.index + 1);
      }
      scores.set(v.choice, entry);
    }
  }
  return [...scores.values()].sort(
    (a, b) => b.score - a.score || a.choice.localeCompare(b.choice, "en"),
  );
}

// Compare the revision and apply the decision inside one browser transaction.
function editorialStore(namespace, change) {
  return new Promise((resolve, reject) => {
    if (!/^[a-f0-9]{32}$/.test(namespace)) return reject();
    const request = indexedDB.open("cinebase.editorial.v1", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("profiles");
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      const tx = db.transaction("profiles", change ? "readwrite" : "readonly");
      db.close();
      const store = tx.objectStore("profiles");
      const read = store.get(namespace);
      let profile,
        changed = false,
        conflict = false;
      read.onsuccess = () => {
        profile = read.result ?? editorialProfile();
        if (!change) return;
        conflict = change.revision !== profile.revision;
        if (!conflict) {
          changed = editorialChange(profile, change.id, change.operation, change.vote);
          if (changed) store.put(profile, namespace);
        }
      };
      tx.oncomplete = () => resolve({ profile, changed, conflict });
      tx.onabort = () => reject(tx.error);
    };
  });
}

function editorialPreferences(root, project, timeline) {
  const panel = element("details", "");
  panel.className = "preferences";
  const body = element("section", "");
  const status = element("p", "");
  status.setAttribute("role", "status");
  panel.append(element("summary", "Preferencje montażu"), status, body);
  root.append(panel);
  const { id, kind } = project;
  let doc = timeline.draft,
    index = 0,
    category = "shot",
    choice;
  let profile,
    channel,
    broadcastPending = false,
    retryNeeded = false,
    closed = false,
    generation = 0;
  const button = (label, run) => {
    const node = action(label, run);
    node.type = "button";
    return node;
  };
  const names = () => editorialChoices[category][1];
  function context() {
    return { kind, index, category, version: doc.version, role: shots[index]?.role };
  }
  let shots = [];
  function ranking() {
    return editorialRank(profile, id, context());
  }
  function leader() {
    const ranked = ranking();
    return ranked[0]?.score > 0
      ? ranked
          .filter((r) => r.score === ranked[0].score)
          .map((r) => names()[r.choice])
          .join(" / ")
      : "brak";
  }
  async function refresh(operation, accepted) {
    if (closed || !panel.open) return;
    const current = ++generation;
    const previous = profile && leader();
    const change = operation && {
      operation,
      id,
      revision: profile.revision,
      vote: { ...context(), choice, accepted },
    };
    body.inert = true;
    try {
      const result = await editorialStore(timeline.namespace, change);
      if (result.changed && !closed) channel?.postMessage(null);
      if (closed || current !== generation) return;
      profile = result.profile;
      if (operation) retryNeeded = result.conflict;
      status.textContent = retryNeeded
        ? "Dane zmieniły się w innej karcie. Sprawdź i ponów."
        : !operation
          ? ""
          : !result.changed
            ? "Ocena już zapisana."
            : operation === "rate" || operation === "undo"
              ? (operation === "rate" ? "Zapisano. " : "Cofnięto. ") +
                (previous === leader()
                  ? "Pierwszy wybór bez zmian."
                  : "Pierwszy wybór: " + previous + " → " + leader())
              : "Zapisano ustawienia.";
      render();
    } catch {
      if (current !== generation) return;
      body.replaceChildren();
      status.textContent =
        "Brak dostępu do pamięci przeglądarki. Sprawdź ustawienia i wolne miejsce.";
    } finally {
      if (current === generation) {
        body.inert = false;
        if (broadcastPending) {
          broadcastPending = false;
          refresh();
        }
      }
    }
  }
  function render() {
    const history = profile.projects[id];
    body.replaceChildren(
      element(
        "p",
        "Tylko w tej przeglądarce. Oceniasz wybory ręcznie. Bez wysyłania ocen i trenowania modeli.",
      ),
    );
    if (!history) {
      body.append(
        element("p", "Projekt wyłączony. Nie zapisuje ocen i nie korzysta z podpowiedzi."),
      );
      if (profile.enabled || !Object.keys(profile.projects).length)
        body.append(button("Włącz dla tego projektu", () => refresh("include")));
    } else if (profile.enabled) {
      if (doc.version && shots.length && !timeline.stale) editor();
      else
        body.append(
          element("p", "Zapisz wersję z aktualnymi ujęciami lub slajdami, aby ją ocenić."),
        );
    }
    const settings = element("div", "");
    if (profile.enabled)
      settings.append(button("Wstrzymaj we wszystkich projektach", () => refresh("pause")));
    else if (Object.keys(profile.projects).length)
      settings.append(button("Wznów dla dołączonych projektów", () => refresh("resume")));
    if (history) {
      if (!profile.enabled) body.append(element("p", "Wstrzymano oceny i podpowiedzi."));
      const log = element("details", "");
      log.append(element("summary", "Historia ocen projektu · " + history.length));
      for (const v of history.slice().reverse()) {
        const [title, options] = editorialChoices[v.category];
        log.append(
          element(
            "p",
            "Wersja " +
              v.version +
              " · poz. " +
              (v.index + 1) +
              " · " +
              title +
              " · " +
              options[v.choice] +
              (v.accepted ? " · Tak" : " · Nie"),
          ),
        );
      }
      body.append(log);
      if (history.length)
        settings.append(button("Cofnij ostatnią ocenę projektu", () => refresh("undo")));
      settings.append(
        button("Wyłącz projekt i usuń jego oceny", () => {
          if (confirm("Usunąć wszystkie oceny tego projektu?")) refresh("exclude");
        }),
      );
    }
    if (Object.keys(profile.projects).length)
      settings.append(
        button("Wyzeruj preferencje katalogu", () => {
          if (confirm("Usunąć oceny wszystkich projektów w tym katalogu i wyłączyć podpowiedzi?"))
            refresh("reset");
        }),
      );
    body.append(settings);
  }
  function editor() {
    function menu(label, options, value, select) {
      const field = element("label", label);
      const input = element("select", "");
      for (const [key, title] of Object.entries(options)) input.add(new Option(title, key));
      input.value = value;
      input.onchange = () => {
        retryNeeded = false;
        status.textContent = "";
        select(input.value);
        render();
      };
      field.append(input);
      body.append(field);
    }
    const shot = shots[index];
    const defaults = {
      ...shot,
      type: "small",
      agent: "text",
      music: doc.editor?.track ? "calm" : "ambient",
    };
    choice ??= defaults[category];
    menu(
      "Wersja " + doc.version,
      shots.map(
        (s, i) =>
          (doc.plan ? "Ujęcie " : "Slajd ") +
          (i + 1) +
          (doc.plan ? " · " + reviewTime(s.start) : ""),
      ),
      index,
      (v) => {
        index = Number(v);
        choice = null;
      },
    );
    menu(
      "Co oceniasz?",
      editorialCategories(doc),
      category,
      (key) => {
        category = key;
        choice = null;
      },
    );
    menu("Wybór montażowy", names(), choice, (key) => {
      choice = key;
    });
    if (category === "type") {
      const brands = savedBrands().filter((b) => Number.isFinite(b?.design?.dialogue?.size));
      if (brands.length) {
        const presets = element("div", "");
        for (const brand of brands) {
          const size = brand.design.dialogue.size;
          presets.append(
            button(brand.name + " · " + size + " px", () => {
              choice = size < 72 ? "small" : "large";
              render();
            }),
          );
        }
        body.append(element("p", "Wybierz rozmiar z zapisanego stylu:"), presets);
      }
    }
    const buttons = element("div", "");
    buttons.append(
      button("Akceptuję", () => refresh("rate", true)),
      button("Odrzucam", () => refresh("rate", false)),
    );
    body.append(buttons);
    const ranked = ranking();
    body.append(
      element(
        "strong",
        ranked[0]?.score > 0 ? "Podpowiedź: " + leader() : "Brak przewagi zaakceptowanych wyborów.",
      ),
    );
    if (!ranked.length) return;
    body.append(
      element(
        "p",
        "Tak +1, nie −1. Taki sam format i pozycja w historii (początek, środek, koniec) liczą się dodatkowo po ±1.",
      ),
    );
    for (const row of ranked) {
      body.append(
        element(
          "p",
          names()[row.choice] +
            " · wynik " +
            row.score +
            " (tak " +
            row.yes +
            ", nie " +
            row.no +
            ", format " +
            row.format +
            ", pozycja " +
            row.position +
            ")" +
            (row.example ? " · Przykład: " + row.example : ""),
        ),
      );
    }
  }
  function select(docToRate, frame, proposal) {
    doc = docToRate;
    shots = editorialShots(doc, state.items);
    index =
      proposal?.index ??
      (doc.plan
        ? Math.max(
            0,
            shots.findLastIndex((s) => s.start <= frame),
          )
        : 0);
    category = proposal ? "agent" : "shot";
    choice = proposal?.choice;
  }
  panel.ontoggle = () => {
    if (closed) return;
    if (panel.open) {
      if (!channel && typeof BroadcastChannel !== "undefined") {
        channel = new BroadcastChannel("cinebase.editorial." + timeline.namespace);
        channel.onmessage = () => {
          // A passive read must not supersede an in-flight vote's conflict result.
          if (body.inert) broadcastPending = true;
          else refresh();
        };
      }
      refresh();
    } else {
      generation++;
      broadcastPending = retryNeeded = false;
      body.replaceChildren();
      status.textContent = "";
      profile = undefined;
    }
  };
  return {
    focus(snapshot, frame, proposal) {
      select(snapshot, frame, proposal);
      if (panel.open) refresh();
      panel.open = true;
      panel.scrollIntoView({ block: "nearest" });
    },
    update() {
      select(timeline.draft, 0);
      if (panel.open) refresh();
    },
    close() {
      closed = true;
      channel?.close();
    },
  };
}
