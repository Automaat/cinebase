"use strict";

const brandsKey = "cinebase.brands.v1";
function savedBrands() {
  try {
    const saved = JSON.parse(localStorage.getItem(brandsKey));
    if (Array.isArray(saved)) return saved;
    const legacy = JSON.parse(localStorage.getItem("cinebase.style.v1"));
    if (legacy) return [{ name: "Mój styl", design: legacy }];
  } catch {}
  return [];
}

(() => {
  const lab = $("typeLab"),
    movie = $("typeVideo"),
    seek = $("typeSeek");
  const hex = (rgb) =>
    "#" + rgb.map((c) => c.toString(16).padStart(2, "0")).join("");
  const rgb = (id) =>
    $(id)
      .value.slice(1)
      .match(/../g)
      .map((v) => parseInt(v, 16));
  let session = 0,
    selected = 0,
    role = "dialogue",
    source,
    path,
    busy = false;
  let styles = [],
    tiles = [],
    base = [],
    timer,
    scans,
    currentFrame;
  const message = (text) => ($("typeStatus").textContent = text);
  const ranges = [
    ["size", "Rozmiar", " px", [48, 104], [64, 160]],
    ["tracking", "Odstęp liter", " %", [-2, 12], [-2, 12]],
    ["position", "Pozycja od góry", " %", [60, 78], [18, 44]],
    ["margin", "Margines boczny", " %", [5, 22], [5, 22]],
  ];
  const sliders = ranges.map(([key, label, unit]) => {
    const row = element("label", label);
    const input = document.createElement("input"),
      value = element("output", "");
    input.type = "range";
    input.oninput = () => {
      value.textContent = input.value + unit;
      change(key, Number(input.value));
    };
    row.append(value, input);
    $("typeSliders").append(row);
    return { input, value };
  });
  function templates(fonts) {
    const type = (index, size, tracking, position, backdrop) => ({
      font: (fonts[index] || fonts[0]).key,
      size,
      tracking,
      position,
      backdrop,
      margin: 9,
      wrap: true,
    });
    return [
      {
        name: "Reportaż",
        title: type(0, 116, 1, 25, "shadow"),
        dialogue: type(1, 84, 0, 70, "plate"),
      },
      {
        name: "Dziennik",
        title: type(2, 148, 1, 27, "shadow"),
        dialogue: type(0, 86, 0, 69, "shadow"),
      },
      {
        name: "Plakat",
        title: type(3, 154, 4, 24, "ink"),
        dialogue: type(4, 82, 0, 71, "plate"),
      },
    ];
  }
  function design(i) {
    const { title, dialogue } = styles[i];
    return { version: 1, heading: $("typeText").value.trim(), title, dialogue };
  }
  function change(key, value) {
    styles[selected][role][key] = value;
    schedule([selected]);
  }
  function controls(resetName = true) {
    const style = styles[selected][role];
    $("typeName").textContent = styles[selected].name;
    $("typeFont").value = style.font;
    $("typeWrap").checked = style.wrap;
    $("typeBg").value = style.backdrop;
    $("typeColor").value = style.colors
      ? hex(style.colors.text)
      : style.backdrop === "ink"
        ? "#131315"
        : "#fffbf0";
    $("typeFill").value = style.colors
      ? hex(style.colors.background)
      : { ink: "#ffc960", plate: "#0a0c10", shadow: "#000000" }[style.backdrop];
    if (resetName) $("brandName").value = styles[selected].name;
    $("typeDialogue").setAttribute("aria-pressed", role === "dialogue");
    $("typeTitle").setAttribute("aria-pressed", role === "title");
    ranges.forEach(([key, , unit, dialogue, title], i) => {
      const { input, value } = sliders[i];
      [input.min, input.max] = role === "dialogue" ? dialogue : title;
      input.value = style[key];
      value.textContent = style[key] + unit;
    });
    tiles.forEach((tile, i) =>
      tile.button.setAttribute("aria-pressed", selected === i),
    );
  }
  function paint() {
    if (!currentFrame) return;
    for (const { canvas, layer } of tiles) {
      const ctx = canvas.getContext("2d");
      ctx.drawImage(currentFrame, 0, 0, 540, 960);
      if (layer) ctx.drawImage(layer, 0, 0, 540, 960);
    }
    $("typeMini")
      .getContext("2d")
      .drawImage(tiles[selected].canvas, 0, 0, 270, 480);
  }
  $("typeZoom").onclick = () =>
    tiles[selected].button.scrollIntoView({
      block: "center",
      inline: "center",
    });
  function setFrame() {
    if (movie.readyState < 2 || movie.seeking || !lab.open) return;
    currentFrame = document.createElement("canvas");
    currentFrame.width = 540;
    currentFrame.height = 960;
    currentFrame.getContext("2d").drawImage(movie, 0, 0, 540, 960);
    seek.value = movie.currentTime;
    $("typeTime").textContent = clock(movie.currentTime * 1000);
    paint();
  }
  movie.onloadedmetadata = () => {
    seek.max = Math.max(0, movie.duration - 0.05);
    movie.currentTime = Math.min(Number(seek.max), preview.currentTime || 1);
  };
  movie.onloadeddata = setFrame;
  movie.onseeked = setFrame;
  movie.onerror = () => {
    if (lab.open) message("Nie udało się odczytać filmu.");
  };
  seek.oninput = () => {
    movie.currentTime = Number(seek.value);
  };
  async function lighting(bright) {
    const id = session;
    if (!Number.isFinite(movie.duration)) return;
    if (!scans) {
      const values = [];
      seek.disabled = $("typeLight").disabled = $("typeDark").disabled = true;
      const tiny = document.createElement("canvas");
      tiny.width = 18;
      tiny.height = 32;
      const ctx = tiny.getContext("2d", { willReadFrequently: true });
      try {
        for (let i = 0; i < 8; i++) {
          const time = (movie.duration * (i + 0.5)) / 8;
          await new Promise((resolve, reject) => {
            const done = () => {
              clearTimeout(timeout);
              resolve();
            };
            const timeout = setTimeout(() => {
              movie.removeEventListener("seeked", done);
              reject(Error());
            }, 4500);
            movie.addEventListener("seeked", done, { once: true });
            movie.currentTime = time;
          });
          if (id !== session) return;
          ctx.drawImage(movie, 0, 0, 18, 32);
          const pixels = ctx.getImageData(0, 0, 18, 32).data;
          let luma = 0;
          for (let p = 0; p < pixels.length; p += 4)
            luma +=
              pixels[p] * 0.21 + pixels[p + 1] * 0.72 + pixels[p + 2] * 0.07;
          values.push({ time, luma });
        }
        scans = values.sort((a, b) => a.luma - b.luma);
      } catch {
        if (id === session) message("Wybierz kadr suwakiem.");
        return;
      } finally {
        if (id === session)
          seek.disabled =
            $("typeLight").disabled =
            $("typeDark").disabled =
              false;
      }
    }
    movie.currentTime = scans[bright ? scans.length - 1 : 0].time;
  }
  $("typeLight").onclick = () => lighting(true);
  $("typeDark").onclick = () => lighting(false);
  async function sample(i) {
    const tile = tiles[i],
      id = session,
      n = ++tile.seq;
    try {
      const response = await fetch("/api/" + path + "/preview", {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Cinebase": "1" },
        body: JSON.stringify({
          design: design(i),
          index: Number($("typeQuote").value),
        }),
      });
      if (!response.ok) throw Error();
      const bitmap = await createImageBitmap(await response.blob());
      if (id !== session || tile.seq !== n) {
        bitmap.close();
        return;
      }
      tile.layer?.close();
      tile.layer = bitmap;
      paint();
    } catch {
      if (id === session && tile.seq === n)
        message("Sprawdź znaki w tekście i dostępność kroju.");
    }
  }
  const pending = new Set();
  function schedule(indices) {
    clearTimeout(timer);
    for (const i of indices) {
      pending.add(i);
      tiles[i].seq++;
    }
    timer = setTimeout(() => {
      for (const i of pending) sample(i);
      pending.clear();
    }, 135);
  }
  function setup() {
    $("specimens").replaceChildren();
    tiles = styles.map(({ name }, i) => {
      const button = action("", () => {
        selected = i;
        controls();
        paint();
      });
      const canvas = document.createElement("canvas");
      canvas.width = 540;
      canvas.height = 960;
      button.append(canvas, element("span", name));
      $("specimens").append(button);
      return { button, canvas, seq: 0 };
    });
    controls();
    styles.forEach((_, i) => sample(i));
  }
  function versions() {
    const list = $("typeVersions");
    list.replaceChildren();
    for (const v of source.versions) {
      const row = element("div", "");
      const link = element("a", "MP4 · " + v.id.slice(0, 7));
      link.href = "/styles/" + $("revision").value + "/" + v.id;
      link.target = "_blank";
      const apply = action("Wczytaj styl", () => {
        if (!available(v.design))
          return message("Brakuje zapisanej wersji fontu.");
        const { title, dialogue, heading } = structuredClone(v.design);
        Object.assign(styles[selected], { title, dialogue });
        if (source.can_title) $("typeText").value = heading;
        controls();
        schedule(tiles.map((_, i) => i));
      });
      const download = element("a", "Pobierz");
      download.href = link.href;
      download.download = $("revision").value + "-" + v.id.slice(0, 7) + ".mp4";
      row.append(link, download, apply);
      const label = (style) =>
        source.fonts.find((f) => f.key === style.font)?.name ||
        "Niedostępny krój";
      list.append(
        element(
          "p",
          [v.design.heading && label(v.design.title), label(v.design.dialogue)]
            .filter(Boolean)
            .join(" / "),
        ),
        row,
      );
    }
  }
  function available(style) {
    return (
      style?.version === 1 &&
      [style.title, style.dialogue].every((s) =>
        source.fonts.some((f) => f.key === s?.font),
      )
    );
  }
  function brandOptions() {
    $("brandList").replaceChildren(
      new Option("Wczytaj styl…", ""),
      ...savedBrands().map(({ name }) => new Option(name, name)),
    );
  }
  $("brandList").onchange = (e) => {
    const brand = savedBrands().find((b) => b.name === e.target.value);
    if (!brand) return;
    if (!available(brand.design)) return message("Brakuje zapisanego kroju.");
    const { title, dialogue } = brand.design;
    Object.assign(styles[selected], { title, dialogue, name: brand.name });
    tiles[selected].button.lastChild.textContent = brand.name;
    controls();
    schedule([selected]);
  };
  $("typeOpen").onclick = async () => {
    preview.pause();
    const id = ++session;
    const slug = $("revision").value;
    path = "styles/" + slug;
    try {
      const data = await api(path);
      if (
        id !== session ||
        !$("screening").open ||
        $("revision").value !== slug
      )
        return;
      source = data;
      const cut = revisions.find((c) => c.slug === slug);
      selected = 0;
      role = "dialogue";
      scans = null;
      currentFrame = null;
      $("typeCut").textContent = " / " + cut.name;
      $("typeFont").replaceChildren(
        ...data.fonts.map((f) => new Option(f.name, f.key)),
      );
      $("typeQuote").replaceChildren(
        ...(data.cards.length
          ? data.cards.map((c, i) => new Option(c.text, i))
          : [new Option("Światło nad Łodzią · przykład", 0)]),
      );
      $("typeRender").hidden = !data.cards.length && !data.can_title;
      $("typeText").disabled = !data.can_title;
      $("typeLocked").hidden = data.can_title;
      $("typeText").value = data.can_title
        ? (
            cut.name
              .split(" · ")
              .filter((s) => !/^([ABC]|test [ABC])$/i.test(s))
              .at(-1) || cut.name
          ).slice(0, 64)
        : "";
      seek.disabled = $("typeLight").disabled = $("typeDark").disabled = false;
      base = templates(data.fonts);
      styles = structuredClone(base);
      brandOptions();
      const saved = savedBrands().find((b) => available(b.design));
      if (saved) {
        const { title, dialogue } = saved.design;
        Object.assign(styles[0], { title, dialogue, name: saved.name });
      }
      message("");
      versions();
      setup();
      lab.showModal();
      $("typeOpen").textContent = "Typografia";
      $("specimens").scrollLeft = 0;
      lab.scrollTop = 0;
      movie.src = "/cut/" + slug + "/vertical.mp4";
    } catch {
      $("typeOpen").textContent = "Brak podglądu";
    }
  };
  $("typeClose").onclick = () => lab.close();
  lab.onclose = () => {
    session++;
    clearTimeout(timer);
    pending.clear();
    movie.removeAttribute("src");
    movie.load();
    for (const tile of tiles) tile.layer?.close();
  };
  $("typeReset").onclick = () => {
    styles[selected] = structuredClone(base[selected]);
    tiles[selected].button.lastChild.textContent = styles[selected].name;
    controls();
    schedule([selected]);
  };
  $("typeDialogue").onclick = () => {
    role = "dialogue";
    controls(false);
  };
  $("typeTitle").onclick = () => {
    role = "title";
    controls(false);
  };
  $("typeFont").onchange = (e) => change("font", e.target.value);
  $("typeBg").onchange = (e) => {
    change("backdrop", e.target.value);
    controls(false);
  };
  $("typeColor").oninput = $("typeFill").oninput = () =>
    change("colors", { text: rgb("typeColor"), background: rgb("typeFill") });
  $("typeWrap").onchange = (e) => change("wrap", e.target.checked);
  $("typeQuote").onchange = $("typeText").oninput = () =>
    schedule(tiles.map((_, i) => i));
  $("typeSave").onclick = () => {
    const name = $("brandName").value.trim();
    if (!name) return message("Podaj nazwę stylu.");
    try {
      const rest = savedBrands().filter((b) => b.name !== name);
      const preset = { name, design: { ...design(selected), heading: "" } };
      localStorage.setItem(brandsKey, JSON.stringify([preset, ...rest]));
      tiles[selected].button.lastChild.textContent = styles[selected].name =
        name;
      brandOptions();
      message("Zapisano styl na tym urządzeniu.");
    } catch {
      message("Przeglądarka zablokowała zapis.");
    }
  };
  $("typeRender").onclick = async () => {
    if (busy) return;
    const id = session,
      style = structuredClone(design(selected));
    busy = $("typeRender").disabled = true;
    message("Mac przygotowuje nowy plik MP4…");
    try {
      const result = await api(path, style);
      if (id !== session) return;
      source.versions = [
        { id: result.id, design: style },
        ...source.versions.filter((v) => v.id !== result.id),
      ];
      versions();
      message("Wersja gotowa. Oryginał zachowany.");
      $("typeVersions").scrollIntoView({ block: "nearest" });
    } catch {
      if (id === session)
        message("Nie udało się wyeksportować. Sprawdź font i log Studio.");
    } finally {
      busy = $("typeRender").disabled = false;
    }
  };
})();
