"use strict";

(() => {
  const desk = $("trackDesk"),
    movie = $("trackMovie"),
    language = $("trackLanguage"),
    format = $("trackFormat"),
    brand = $("trackBrand"),
    fields = $("trackFields"),
    subtitles = movie.addTextTrack("subtitles", "Podgląd"),
    dirty = new Set();
  let slug, data, brands;
  const path = () => "styles/" + slug + "/tracks";
  const cards = () => data.tracks[language.value];
  const other = () => (language.value === "pl" ? "en" : "pl");
  const message = (text) => ($("trackStatus").textContent = text);
  const design = () => brands[brand.selectedIndex]?.design;

  function download(blob, name) {
    const link = document.createElement("a");
    link.href = URL.createObjectURL(blob);
    link.download = slug + "-" + name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 60000);
  }
  function previewText() {
    subtitles.mode = "showing";
    for (const cue of Array.from(subtitles.cues)) subtitles.removeCue(cue);
    for (const { start, end, text } of cards()) {
      if (start >= 0 && end > start && end <= data.frames)
        subtitles.addCue(
          new VTTCue(
            start / 30,
            end / 30,
            text.replaceAll("&", "&amp;").replaceAll("<", "&lt;"),
          ),
        );
    }
  }
  function changed() {
    dirty.add(language.value);
    $("trackDownload").hidden = true;
    message("Niezapisane zmiany · " + [...dirty].join(", ").toUpperCase());
    previewText();
  }
  function list() {
    $("trackDownload").hidden = true;
    $("trackTranslate").textContent = data.translator
      ? "Tłumacz na " + other().toUpperCase()
      : "Kopiuj do " + other().toUpperCase();
    $("trackHint").textContent = data.translator
      ? "Tłumaczenie lokalne. Sprawdź tekst przed zapisem."
      : "Brak tłumacza. Skopiuj napisy i popraw tekst ręcznie.";
    $("trackCards").replaceChildren(
      ...cards().map((card, index) => {
        const row = element("div", "");
        row.className = "trackRow";
        const text = element("input", "");
        text.value = card.text;
        text.placeholder = "Wpisz napis";
        text.lang = language.value;
        text.setAttribute("aria-label", "Napis " + (index + 1));
        text.oninput = () => {
          card.text = text.value;
          changed();
        };
        row.append(text);
        for (const [key, name] of [
          ["start", "Od"],
          ["end", "Do"],
        ]) {
          const label = element("label", name);
          const input = element("input", "");
          input.type = "number";
          input.min = 0;
          input.max = data.frames;
          input.value = card[key];
          input.oninput = () => {
            card[key] = input.valueAsNumber;
            changed();
          };
          label.append(input);
          row.append(label);
        }
        row.append(
          action("Pokaż", () => {
            if (Number.isFinite(card.start))
              movie.currentTime = card.start / 30;
            movie.scrollIntoView({ block: "center" });
          }),
          action("Usuń", () => {
            cards().splice(index, 1);
            changed();
            list();
          }),
        );
        return row;
      }),
    );
    previewText();
  }
  function loadStyles() {
    const available = (style) => data.fonts.some((f) => f.key === style?.font);
    brands = savedBrands().filter(
      ({ design }) => available(design.title) && available(design.dialogue),
    );
    brand.replaceChildren(...brands.map((b) => new Option(b.name)));
    brand.add(new Option(data.fonts.length ? "Bez stylu" : "Brak krojów"));
    $("trackStyle").disabled = !data.fonts.length;
    brand.onchange();
  }
  brand.onchange = () => {
    $("trackRender").disabled = !design();
    $("trackHeading").disabled = !design();
    $("trackDownload").hidden = true;
  };
  function loadMovie() {
    const time = movie.currentTime || 0;
    movie.onloadedmetadata = () => {
      movie.currentTime = Math.min(time, (data.frames - 1) / 30);
      previewText();
    };
    movie.src = "/cut/" + slug + "/" + format.value + ".mp4";
  }
  $("tracksOpen").onclick = async () => {
    preview.pause();
    const requested = $("revision").value;
    try {
      const result = await api("styles/" + requested + "/tracks");
      if (
        !$("screening").open ||
        desk.open ||
        requested !== $("revision").value
      )
        return;
      slug = requested;
      data = result;
      language.value = "pl";
      format.value = "vertical";
      $("trackHeading").value = "";
      $("trackTiming").textContent =
        "Klatki · 30 kl./s · od 0 do " + data.frames + " (bez ostatniej)";
      dirty.clear();
      message("");
      loadStyles();
      list();
      desk.showModal();
      desk.scrollTop = 0;
      loadMovie();
    } catch {
      toast("Nie udało się odczytać napisów.");
    }
  };
  $("trackStyle").onclick = () => {
    movie.pause();
    $("typeOpen").click();
  };
  $("typeLab").addEventListener("close", () => {
    if (desk.open) loadStyles();
  });
  language.onchange = () => {
    message(
      dirty.size ? "Niezapisane · " + [...dirty].join(", ").toUpperCase() : "",
    );
    list();
  };
  format.onchange = loadMovie;
  $("trackAdd").onclick = () => {
    const start = Math.min(data.frames - 1, Math.floor(movie.currentTime * 30));
    const next = cards().find((card) => card.end > start);
    if (next && next.start <= start)
      return message("W tym miejscu jest już napis.");
    const index = next ? cards().indexOf(next) : cards().length;
    cards().splice(index, 0, {
      start,
      end: Math.min(start + 60, next?.start ?? data.frames),
      text: "",
    });
    changed();
    list();
    $("trackCards").children[index].firstChild.focus();
  };

  async function run(work) {
    if (fields.disabled) return;
    fields.disabled = true;
    message("Przetwarzanie…");
    try {
      await work();
    } catch (e) {
      if (e.status === 422)
        return message(
          "Sprawdź zakresy klatek i znaki. Skróć napisy lub zmień styl, jeśli tekst nie mieści się w kadrze.",
        );
      message(
        e.status === 409
          ? "Konflikt lub trwający eksport. Zachowaj napisy jako SRT i otwórz ponownie."
          : "Nie udało się. Sprawdź czas, długość tekstu, znaki i dostępność narzędzi.",
      );
    } finally {
      fields.disabled = false;
    }
  }
  function request(action) {
    const preset = action === "translate" || action.save ? design() : undefined;
    return api(path(), {
      language: language.value,
      cards: cards(),
      action,
      preset,
    });
  }
  $("trackSave").onclick = () =>
    run(async () => {
      const result = await request({ save: { revision: data.revision } });
      data.revision = result.revision;
      dirty.delete(language.value);
      message(
        dirty.size ? "Do zapisania · " + other().toUpperCase() : "Zapisano",
      );
    });
  $("trackSrt").onclick = () =>
    run(async () => {
      const { srt } = await request("srt");
      download(
        new Blob([srt], { type: "application/x-subrip" }),
        language.value + ".srt",
      );
      message("Przygotowano SRT");
    });
  $("trackRender").onclick = () =>
    run(async () => {
      const { id } = await request({ render: design() });
      const link = $("trackDownload");
      link.href = "/styles/" + slug + "/" + id;
      link.download = slug + "-" + language.value + ".mp4";
      link.hidden = false;
      message("Gotowy film z napisami · " + language.value.toUpperCase());
    });
  $("trackTranslate").onclick = () => {
    if (!cards().length) return message("Najpierw dodaj napisy.");
    const target = other();
    if (
      data.tracks[target].length &&
      !confirm("Zastąpić tekst i czas na ścieżce " + target.toUpperCase() + "?")
    )
      return;
    run(async () => {
      let translated;
      if (data.translator) {
        try {
          translated = (await request("translate")).cards;
        } catch (e) {
          if (e.status !== 502 && e.status !== 503) throw e;
          data.translator = false;
          list();
          return message("Tłumacz niedostępny. Zachowano obie ścieżki.");
        }
      }
      data.tracks[target] = translated || structuredClone(cards());
      language.value = target;
      changed();
      list();
    });
  };
  $("trackCover").onclick = () =>
    run(async () => {
      movie.pause();
      if (movie.readyState < 2 || movie.seeking)
        return message("Poczekaj na załadowanie kadru.");
      const landscape = format.value === "landscape";
      const canvas = document.createElement("canvas");
      canvas.width = landscape ? 1920 : 1080;
      canvas.height = landscape ? 1080 : 1920;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(movie, 0, 0, canvas.width, canvas.height);
      const frame = Math.floor(movie.currentTime * 30);
      const heading = design() ? $("trackHeading").value.trim() : "";
      if (heading) {
        const response = await fetch("/api/styles/" + slug + "/cover", {
          method: "POST",
          headers: { "Content-Type": "application/json", "X-Cinebase": "1" },
          body: JSON.stringify({ design: { ...design(), heading }, landscape }),
        });
        if (!response.ok) throw Error();
        const layer = await createImageBitmap(await response.blob());
        ctx.drawImage(layer, 0, 0);
        layer.close();
      }
      const blob = await new Promise((resolve) => canvas.toBlob(resolve));
      download(blob, format.value + "-" + frame + ".png");
      message("Przygotowano okładkę");
    });
  function canClose() {
    return (
      !fields.disabled &&
      (!dirty.size || confirm("Odrzucić niezapisane zmiany napisów?"))
    );
  }
  $("trackClose").onclick = () => {
    if (canClose()) desk.close();
  };
  desk.oncancel = (e) => {
    if (!canClose()) e.preventDefault();
  };
  desk.onclose = () => {
    movie.onloadedmetadata = null;
    movie.removeAttribute("src");
    movie.load();
  };
})();
