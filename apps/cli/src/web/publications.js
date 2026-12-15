"use strict";

const openingNames = { scene: "Scena", speech: "Wypowiedź", photo: "Zdjęcie" };
const publicationNumber = new Intl.NumberFormat("pl-PL", { maximumFractionDigits: 2 });

function referenceAnalysis(reference, posts, candidates) {
  const { opening, seconds } = reference;
  const total = seconds.reduce((sum, s) => sum + s, 0);
  const following = (total - seconds[0]) / (seconds.length - 1);
  const own = posts.filter((p) => p.reference === reference.id);
  const others = posts.filter((p) => p.reference !== reference.id);
  const mean = (group, key) => {
    const values = group
      .filter((p) => p.published && p.metrics[key] != null)
      .map((p) => p.metrics[key]);
    return values.length
      ? { n: values.length, value: values.reduce((a, b) => a + b, 0) / values.length }
      : null;
  };
  const measures = ["retention", "saves", "shares"].map((key) => ({
    own: mean(own, key),
    baseline: mean(others, key),
  }));
  const { own: observed, baseline } = measures[0];
  const shorter =
    observed &&
    baseline &&
    observed.n >= 2 &&
    baseline.n >= 2 &&
    observed.value < baseline.value &&
    seconds[0] > 1;
  const duration = shorter ? Math.ceil(seconds[0] / 2) : seconds[0];
  const matches = candidates.filter((c) => {
    if (opening === "photo") return c.jpeg;
    return !c.jpeg && c.speech === (opening === "speech") && c.end - c.start >= duration * 1000;
  });
  const match = matches.find((c) => c.accepted) ?? matches[0];
  return { total, following, measures, shorter, duration, match };
}

function publicationMedia(trip) {
  return new Map(
    state.items
      .filter(
        (i) =>
          state.trip?.id === trip &&
          inTrip(i.id) &&
          (i.kind === "video" || (i.kind === "photo" && /\.jpe?g$/i.test(i.path))),
      )
      .map((i) => [i.id, i]),
  );
}

function publicationPreview(item, text, span) {
  const button = action(text, () => {
    if (!inTrip(item.id)) return;
    visible = [entry(item, span)];
    openItem(0);
  });
  button.prepend(tripImage(item));
  return button;
}

function publicationSummary(measures) {
  const format = (m, unit) =>
    m ? publicationNumber.format(m.value) + unit + " (n=" + m.n + ")" : "—";
  return measures.map(({ own, baseline }, i) => {
    const unit = i === 0 ? "%" : "";
    return (
      ["Retencja", "Zapisy", "Udostępnienia"][i] +
      " · " +
      format(own, unit) +
      " / " +
      format(baseline, unit)
    );
  });
}

function drawPublications(trip, { journal, candidates }, save) {
  const { references, calendar } = journal;
  const items = publicationMedia(trip);
  const available = candidates.filter((c) => items.has(c.asset));
  const select = $("publicationForm").elements.reference;
  const chosen = select.value;
  select.replaceChildren(new Option("Wybierz inspirację", ""));
  const library = $("publicationLibrary");
  const agenda = $("publicationCalendar");
  library.replaceChildren();
  agenda.replaceChildren();
  const posts = Object.values(calendar);
  if (!posts.length) agenda.append(element("p", "Brak zaplanowanych publikacji."));
  if (!Object.keys(references).length)
    library.append(element("p", "Dodaj link lub własny materiał i opisz rytm historii."));
  for (const [id, r] of Object.entries(references).reverse()) {
    select.add(new Option("#" + id + " · " + r.title, id, false, id === chosen));
    const card = element("article", "");
    const { total, following, measures, shorter, match, duration } = referenceAnalysis(
      { ...r, id: Number(id) },
      posts,
      available,
    );
    card.append(
      element("strong", "#" + id + " · " + r.title),
      element("p", openingNames[r.opening] + " · " + r.hook),
      element(
        "small",
        r.seconds.join(" → ") +
          " s · razem " +
          total +
          " s · otwarcie " +
          publicationNumber.format((100 * r.seconds[0]) / total) +
          "%",
      ),
      element(
        "small",
        "Po otwarciu " +
          (following > r.seconds[0]
            ? "tempo zwalnia"
            : following < r.seconds[0]
              ? "tempo rośnie"
              : "tempo pozostaje równe") +
          " · kolejne części średnio " +
          publicationNumber.format(following) +
          " s",
      ),
    );
    if (r.url) card.append(element("small", r.url));
    if (r.asset) {
      const item = items.get(r.asset);
      card.append(
        item
          ? publicationPreview(item, "Wzór · " + label(item), null)
          : element("small", "Wzór niedostępny w tym wyjeździe"),
      );
    }
    card.append(
      element("small", "Średnie · ten wzór / pozostałe w wyjeździe"),
      ...publicationSummary(measures).map((text) => element("small", text)),
    );
    const limited = [measures[0].own, measures[0].baseline].some((m) => !m || m.n < 2);
    card.append(
      element(
        "p",
        limited
          ? "Za mało danych o retencji. Propozycja na podstawie rytmu wzoru."
          : shorter
            ? "Niższa średnia retencja. Przetestuj krótsze otwarcie."
            : "Przetestuj rytm wzoru. Wyniki nie dowodzą wpływu otwarcia.",
      ),
    );
    if (match) {
      const span = match.jpeg
        ? null
        : { start_ms: match.start, end_ms: match.start + duration * 1000 };
      card.append(
        publicationPreview(
          items.get(match.asset),
          openingNames[r.opening] +
            " · " +
            duration +
            " s · wydarzenie " +
            match.event +
            " · #" +
            match.asset +
            (match.jpeg ? "" : " od " + publicationNumber.format(match.start / 1000) + " s") +
            (match.accepted ? " · wybrane" : ""),
          span,
        ),
      );
    } else
      card.append(element("small", "Brak pasującego materiału na otwarcie (" + duration + " s)."));
    if (!posts.some((p) => p.reference === Number(id))) {
      card.append(
        action("Usuń inspirację", () => {
          if (confirm("Usunąć tę inspirację?")) save({ op: "remove", reference: Number(id) });
        }),
      );
    }
    library.append(card);
  }
  for (const [id, post] of Object.entries(calendar).sort((a, b) =>
    a[1].day.localeCompare(b[1].day),
  )) {
    const { retention, saves, shares } = post.metrics;
    const card = element("article", "");
    const day = element("input", "");
    day.type = "date";
    day.setAttribute("aria-label", "Dzień publikacji " + id);
    day.value = post.day;
    const schedule = (published) => {
      if (day.value) save({ op: "schedule", id, day: day.value, published });
    };
    const reported = [retention, saves, shares].some((v) => v != null);
    card.append(
      element("strong", post.title + " · ID " + id),
      element(
        "small",
        (post.published ? "Opublikowano" : "Plan") +
          " · wzór #" +
          post.reference +
          " · " +
          references[post.reference].title,
      ),
      day,
      action("Zapisz datę", () => schedule(post.published)),
    );
    if (!reported)
      card.append(
        action(post.published ? "Cofnij do planu" : "Oznacz jako opublikowane", () =>
          schedule(!post.published),
        ),
      );
    if (post.published)
      card.append(
        element(
          "small",
          "Retencja " +
            (retention == null ? "—" : publicationNumber.format(retention) + "%") +
            " · zapisy " +
            (saves ?? "—") +
            " · udostępnienia " +
            (shares ?? "—"),
        ),
      );
    card.append(
      action("Usuń wpis", () => {
        if (confirm("Usunąć wpis wraz z wynikami?")) save({ op: "delete", id });
      }),
    );
    agenda.append(card);
  }
}

let publicationSession;

function resetPublications(trip) {
  publicationSession = null;
  $("publications").hidden = !trip;
  $("publications").open = false;
  $("publicationBody").disabled = true;
  $("publicationStatus").textContent = "";
  $("publicationCalendar").replaceChildren();
  $("publicationLibrary").replaceChildren();
  $("referenceForm").elements.asset.replaceChildren();
  $("publicationForm").elements.reference.replaceChildren();
  for (const form of $("publicationBody").querySelectorAll("form")) form.reset();
}

async function loadPublications() {
  const trip = state.trip?.id;
  if (!trip || !$("publications").open) return;
  const session = (publicationSession = {});
  const current = () => publicationSession === session && state.trip?.id === trip;
  const url = "publications/" + trip;
  const status = $("publicationStatus");
  const body = $("publicationBody");
  body.disabled = true;
  status.textContent = "Wczytuję kalendarz…";
  try {
    const data = await api(url);
    if (!current()) return;
    const asset = $("referenceForm").elements.asset;
    const previous = asset.value;
    asset.replaceChildren(new Option("Bez załącznika", ""));
    for (const [id, item] of publicationMedia(trip))
      asset.add(new Option("#" + id + " · " + label(item), id, false, String(id) === previous));
    const save = async (change, form) => {
      if (!current() || body.disabled) return;
      body.disabled = true;
      status.textContent = "Zapisuję…";
      try {
        await api(url, { revision: data.revision, change });
        if (!current()) return;
        form?.reset();
        if (form === $("referenceForm")) asset.value = "";
        status.textContent = "Zapisano.";
        await loadPublications();
      } catch (error) {
        if (!current()) return;
        body.disabled = false;
        if (error.status === 409) {
          status.textContent = "Zmieniono dane. Zamknij i otwórz panel, aby odświeżyć.";
        } else if (error.status === 422 && change.op === "add") {
          status.textContent =
            "Sprawdź link HTTPS i dane inspiracji. Jeśli materiał zniknął z wyjazdu, wybierz inny.";
        } else if (error.status === 422 || error.status === 413) {
          status.textContent = "Sprawdź dane, identyfikatory opublikowanych wpisów i format pliku.";
        } else {
          status.textContent =
            "Nie potwierdzono zapisu. Sprawdź połączenie ze Studio i otwórz panel ponownie.";
        }
      }
    };
    session.save = save;
    drawPublications(trip, data, save);
    body.disabled = false;
    status.textContent = "";
  } catch {
    if (current()) status.textContent = "Nie udało się odczytać danych. Otwórz panel ponownie.";
  }
}

function initPublications() {
  $("publications").ontoggle = loadPublications;
  $("referenceForm").onsubmit = (e) => {
    e.preventDefault();
    const form = e.target;
    const fields = form.elements;
    const seconds = fields.seconds.value
      .split(",")
      .map((s) => (/^\d+$/.test(s.trim()) ? Number(s) : 0));
    if (
      (!fields.url.value && !fields.asset.value) ||
      (fields.asset.value && !fields.authorized.checked) ||
      seconds.length < 2 ||
      seconds.length > 30 ||
      seconds.some((s) => s < 1 || s > 3600)
    ) {
      $("publicationStatus").textContent =
        "Podaj link HTTPS lub potwierdź prawa do materiału. Wpisz 2–30 czasów od 1 do 3600 s, oddzielonych przecinkiem.";
      return;
    }
    publicationSession.save(
      {
        op: "add",
        authorized: fields.authorized.checked,
        reference: {
          title: fields.title.value,
          hook: fields.hook.value,
          url: fields.url.value,
          seconds,
          asset: Number(fields.asset.value) || null,
          opening: fields.opening.value,
        },
      },
      form,
    );
  };
  $("publicationForm").onsubmit = (e) => {
    e.preventDefault();
    const fields = e.target.elements;
    publicationSession.save(
      {
        op: "plan",
        reference: Number(fields.reference.value),
        title: fields.title.value,
        day: fields.day.value,
      },
      e.target,
    );
  };
  $("metricsForm").onsubmit = async (e) => {
    e.preventDefault();
    const session = publicationSession;
    const { file, data } = e.target.elements;
    const input = file.files[0];
    try {
      if (input && (data.value || input.size > 131072)) throw Error();
      const raw = input
        ? new TextDecoder("utf-8", { fatal: true }).decode(await input.arrayBuffer())
        : data.value;
      if (!raw.trim() || new Blob([raw]).size > 131072) throw Error();
      session.save({ op: "import", data: raw }, e.target);
    } catch {
      if (publicationSession === session)
        $("publicationStatus").textContent = "Wybierz jeden plik lub wklej dane do 128 KiB.";
    }
  };
}
