"use strict";

const gradeWarnings = {
  stale_source: "Zmieniono proxy. Pominięto ustawienia koloru i ruchu.",
  stale_neighbor: "Zmieniono sąsiednie proxy. Użyto jego oryginalnego koloru.",
  clipping: "Sprawdź światła i cienie.",
  no_stabilizer: "Brak filtra stabilizacji. Zachowano oryginalny ruch.",
  blur: "Możliwe rozmycie.",
  framing: "Obiekt blisko krawędzi.",
  no_track: "Brak pewnego śledzenia. Zachowano kadr.",
  no_match: "Brak odpowiedniego odniesienia. Dopasowanie pominięte.",
};
let gradeVersion = 0;
function gradingPanel(item, ready) {
  const panel = $("grading"),
    fields = $("gradeFields"),
    status = $("gradeStatus");
  const pair = $("gradePair"),
    profile = $("gradeProfile"),
    gamut = $("gradeGamut");
  const lut = $("gradeLut"),
    target = $("gradeTarget");
  const version = ++gradeVersion;
  panel.hidden = !ready;
  panel.open = false;
  fields.disabled = pair.hidden = true;
  status.textContent = $("cameraInfo").textContent = "";
  let data;
  const inputs = {
    unknown: [["Nieznany", "unknown"]],
    rec709: [["Rec.709", "rec709"]],
    slog3: [
      ["S-Gamut3.Cine", "sgamut3cine", "sony_cine_"],
      ["S-Gamut3", "sgamut3", "sony_sgamut3_"],
    ],
    dlog: [["D-Gamut", "dgamut", "dji_dlog_"]],
    dlog_m: [["Nieznany", "unknown", "dji_dlogm_"]],
  };
  const photos = state.items.filter(
    (i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path) && inTrip(i.id),
  );
  const picks = boardPicks().map((p) => p.asset);
  const index = picks.indexOf(item.id);
  const adjacent =
    index < 0
      ? null
      : [picks[index - 1], picks[index + 1]].find(
          (id) => id !== item.id && state.playable.includes(id),
        );
  function updateLuts() {
    const prefix = inputs[profile.value][gamut.selectedIndex][2];
    lut.replaceChildren(new Option("Bez LUT", ""));
    for (const { lut: l } of data.luts) {
      if (prefix && l.name.startsWith(prefix))
        lut.add(new Option(l.name, l.sha256 + "/" + l.name));
    }
  }
  function updateProfile() {
    gamut.replaceChildren(
      ...inputs[profile.value].map(([label, code]) => new Option(label, code)),
    );
    updateLuts();
  }
  function populate(s) {
    profile.value = s?.profile || "unknown";
    updateProfile();
    if (s) gamut.value = s.gamut;
    updateLuts();
    const transform = s?.look?.lut;
    if (transform) lut.value = transform.sha256 + "/" + transform.name;
    target.replaceChildren(
      new Option("Wyłączone", "off"),
      new Option(
        adjacent ? "Sąsiednie ujęcie w selekcji" : "Sąsiednie ujęcie w montażu",
        "adjacent",
      ),
      ...photos.map(
        (i) => new Option(label(i) + " · " + i.collection, String(i.id)),
      ),
    );
    const ref = s?.target?.jpeg;
    target.value = ref ? String(ref.id) : s?.target || "off";
    if (
      ref &&
      (photos.find((i) => i.id === ref.id)?.revision ?? null) !== ref.revision
    )
      target.selectedIndex = -1;
    $("gradeSteady").checked = !!s?.stabilize;
    $("gradeTrack").checked = !!s?.portrait;
    if (lut.selectedIndex < 0 || target.selectedIndex < 0)
      status.textContent =
        "Wybierz ponownie LUT lub zdjęcie. Wersja pliku uległa zmianie.";
  }
  panel.ontoggle = async () => {
    if (!panel.open || data || !ready) return;
    try {
      const result = await api("grading/" + item.id);
      if (version !== gradeVersion) return;
      data = result;
      $("cameraInfo").textContent =
        "Dane kamery · " +
        [data.gamma || "profil nieznany", data.gamut || "gamut nieznany"].join(
          " / ",
        );
      populate(data.settings);
      if (data.stale)
        status.textContent =
          "Zmieniono proxy. Sprawdź ustawienia i zapisz ponownie.";
      fields.disabled = false;
    } catch {
      if (version === gradeVersion)
        status.textContent = "Nie udało się odczytać ustawień.";
    }
  };
  profile.onchange = updateProfile;
  gamut.onchange = updateLuts;
  fields.onchange = () => {
    pair.hidden = true;
    status.textContent = "";
  };
  async function submit(save, reset = false) {
    if (!reset && (target.selectedIndex < 0 || lut.selectedIndex < 0)) {
      status.textContent = "Sprawdź wybór LUT i zdjęcia.";
      return;
    }
    const photo = photos.find((i) => String(i.id) === target.value);
    const settings = reset
      ? null
      : {
          profile: profile.value,
          gamut: gamut.value,
          look:
            data.luts.find(
              (l) => l.lut.sha256 + "/" + l.lut.name === lut.value,
            ) || "native",
          target: photo
            ? { jpeg: { id: photo.id, revision: photo.revision ?? null } }
            : target.value,
          stabilize: $("gradeSteady").checked,
          portrait: $("gradeTrack").checked,
        };
    fields.disabled = pair.hidden = true;
    status.textContent = "Przetwarzanie…";
    try {
      const result = await api("grading/" + item.id, {
        source: data.source,
        settings,
        start_ms: readPick().start_ms,
        adjacent,
        save,
      });
      if (version !== gradeVersion) return;
      if (result.reset) {
        populate(null);
        status.textContent = "Przywrócono ustawienia kolekcji.";
        return;
      }
      pair.querySelectorAll("canvas").forEach((canvas, n) => {
        const rgb = atob(result.images[n]);
        const context = canvas.getContext("2d");
        const frame = context.createImageData(180, 320);
        for (let i = 0, j = 0; i < rgb.length; i += 3, j += 4) {
          frame.data[j] = rgb.charCodeAt(i);
          frame.data[j + 1] = rgb.charCodeAt(i + 1);
          frame.data[j + 2] = rgb.charCodeAt(i + 2);
          frame.data[j + 3] = 255;
        }
        context.putImageData(frame, 0, 0);
      });
      pair.hidden = false;

      status.textContent = [
        save ? "Zapisano." : "Podgląd 9:16.",
        ...result.finish.warnings.map((w) => gradeWarnings[w]),
      ].join(" ");
    } catch {
      if (version === gradeVersion)
        status.textContent =
          "Sprawdź zakres, proxy, LUT i zdjęcie. Spróbuj ponownie.";
    } finally {
      if (version === gradeVersion) fields.disabled = false;
    }
  }
  $("gradeCompare").onclick = () => submit(false);
  $("gradeSave").onclick = () => submit(true);
  $("gradeClear").onclick = () => submit(true, true);
}
