"use strict";

function refreshGraphics(slug) {
  const hasArt = slug.startsWith("graphics-");
  $("artTools").hidden = !state.typography;
  $("artOriginal").hidden = $("artPlan").hidden = !hasArt;
  $("artPlan").href = "/cut/" + slug + "/graphics.json";
  $("artOpen").textContent = hasArt ? "Zmień animację" : "Dodaj animację";
}

(() => {
  const lab = $("artLab"),
    select = $("artRoute"),
    font = $("artFont"),
    status = $("artStatus"),
    make = $("artMake");
  let routes = [],
    source,
    pending = false,
    sequence = 0;
  async function recipe(slug) {
    if (!slug.startsWith("graphics-")) return { source: slug };
    const res = await fetch("/cut/" + slug + "/graphics.json");
    if (!res.ok) throw Error();
    return res.json();
  }
  function legend() {
    const r = routes.find((item) => item.name === select.value);
    $("artLegend").textContent = r
      ? r.origin + " → " + r.destination + " · trasa orientacyjna"
      : "Tytuł na tle Twojego nagrania";
  }
  select.onchange = legend;
  $("artOriginal").onclick = async () => {
    try {
      const data = await recipe($("revision").value);
      const original = musicCuts.find((c) => c.slug === data.source);
      if (!original) throw Error();
      switchCut(original);
    } catch {
      toast("Nie znaleziono źródła animacji.");
    }
  };
  $("artOpen").onclick = async () => {
    const id = ++sequence,
      slug = $("revision").value;
    preview.pause();
    make.disabled = true;
    status.textContent = pending
      ? "Trwa renderowanie. Gotowa wersja trafi do Projektów."
      : "Wczytywanie…";
    lab.showModal();
    try {
      const [opts, data] = await Promise.all([api("graphics"), recipe(slug)]);
      if (id !== sequence) return;
      source = data.source;
      routes = opts.routes;
      const previousFont = font.value;
      font.replaceChildren(...opts.fonts.map((f) => new Option(f.name, f.key)));
      font.value = data.font || previousFont || opts.fonts[0].key;
      select.replaceChildren(
        new Option("Tytuł filmowy", ""),
        ...routes.map((r) => new Option("Mapa · " + r.name, r.name)),
      );
      select.value = data.route || "";
      $("artTitle").value = data.title || "";
      $("artKicker").value = data.kicker || "";
      legend();
      if (!pending) {
        make.disabled = false;
        status.textContent = "";
      }
    } catch {
      status.textContent = "Sprawdź lokalne fonty i konfigurację mapy.";
    }
  };
  $("artClose").onclick = () => lab.close();
  $("artForm").onsubmit = async (e) => {
    e.preventDefault();
    if (pending || make.disabled) return;
    const slug = $("revision").value;
    pending = make.disabled = true;
    status.textContent = "Renderuję oba formaty. Możesz zamknąć okno.";
    try {
      const job = await api("graphics", {
        source,
        title: $("artTitle").value.trim(),
        kicker: $("artKicker").value.trim(),
        route: select.value || null,
        font: font.value,
      });
      musicCuts = await waitForEdit(job);
      if ($("screening").open && $("revision").value === slug && !narration.busy()) {
        lab.close();
        preview.pause();
        preview.currentTime = 0;
        switchCut(musicCuts.find((c) => c.slug === job.id));
        preview.play().catch(() => {});
      }
      status.textContent = "Gotowe. Film jest w Projektach.";
    } catch (err) {
      status.textContent =
        err.status === 409
          ? "Trwa inny render. Spróbuj ponownie później."
          : "Nie udało się utworzyć animacji.";
    } finally {
      pending = make.disabled = false;
    }
  };
})();
