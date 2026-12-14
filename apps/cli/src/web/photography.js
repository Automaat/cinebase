"use strict";

(() => {
  const panel = $("photography"),
    player = $("photoPlayer");
  let photos = [],
    hero,
    clips = [],
    slides = [],
    response,
    sequence = 0,
    busy = false,
    album = false;
  const message = (text) => ($("photoNotice").textContent = text);
  const item = (id) => state.items.find((i) => i.id === id);
  const ref = (i) => ({ id: i.id, revision: i.revision });
  const photoURL = (i) => "/image/" + i.id + "?v=" + (i.revision || "");
  const thumb = (src, alt = "") => {
    const img = new Image();
    img.loading = "lazy";
    img.alt = alt;
    img.src = src;
    return img;
  };
  const discoverOffset = () => {
    for (const i of state.items) {
      if (i.collection !== $("photoVideos").value || !i.captured?.endsWith("Z"))
        continue;
      const parts = file(i).match(
        /^DJI_(\d{4})(\d\d)(\d\d)(\d\d)(\d\d)(\d\d)_/,
      );
      if (!parts) continue;
      const [y, m, d, h, min, s] = parts.slice(1).map(Number);
      const delta =
        (Date.UTC(y, m - 1, d, h, min, s) - Date.parse(i.captured)) / 60000;
      const quarter = Math.round(delta / 15) * 15;
      if (Math.abs(quarter) <= 840 && Math.abs(delta - quarter) < 1)
        return quarter;
    }
    return 0;
  };
  for (let n = -840; n <= 840; n += 15) {
    const time =
      String(Math.floor(Math.abs(n) / 60)).padStart(2, "0") +
      ":" +
      String(Math.abs(n) % 60).padStart(2, "0");
    $("photoOffset").add(new Option("UTC" + (n < 0 ? "−" : "+") + time, n));
  }
  function view(showAlbum) {
    album = showAlbum;
    $("albumPanel").hidden = !album || !hero;
    $("clockSettings").hidden = $("photoStory").hidden = album || !hero;
    $("photoRole").textContent = album
      ? "Okładka karuzeli"
      : "Zdjęcie finałowe";
    $("photoAlbum").setAttribute("aria-pressed", album);
    $("photoReel").setAttribute("aria-pressed", !album);
    player.pause();
  }
  function start(chosen) {
    photos = state.items.filter(
      (i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path),
    );
    $("photoChoice").replaceChildren(
      ...photos.map(
        (i) => new Option((i.revision ? "LR · " : "") + file(i), i.id),
      ),
    );
    const videos = unique(
      state.items.filter((i) => i.kind === "video").map((i) => i.collection),
    );
    options(
      "photoVideos",
      videos,
      videos.find((v) => v.includes("pocket")) || videos[0],
    );
    $("photoOffset").value = discoverOffset();
    $("photoAdjust").value = 0;
    $("photoEmpty").hidden = !!photos.length;
    $("photoChoice").hidden = !photos.length;
    panel.showModal();
    panel.scrollTop = 0;
    view(false);
    choose(chosen || photos[0]);
  }
  function choose(photo) {
    hero = photo;
    clips = [];
    slides = [];
    response = null;
    $("storyResult").hidden = true;
    $("photoHero").hidden = !hero;
    $("photoStrip").replaceChildren();
    $("photoVersions").replaceChildren();
    $("albumCaption").value = "";
    $("photoTitle").value = "Zanim powstało to zdjęcie";
    $("photoMeta").textContent = "";
    player.pause();
    player.hidden = true;
    view(album);
    if (!hero) return;
    $("photoChoice").value = hero.id;
    $("photoHero").src = photoURL(hero);
    $("photoMeta").textContent = [
      hero.revision ? "Lightroom" : "JPEG z aparatu",
      hero.captured?.slice(0, 19).replace("T", " "),
      hero.rating > 0 ? "★".repeat(hero.rating) : "",
    ]
      .filter(Boolean)
      .join(" · ");
    const index = photos.indexOf(hero);
    for (const i of photos.slice(Math.max(index - 4, 0), index + 9)) {
      const button = action("", () => choose(i));
      button.setAttribute("aria-pressed", i.id === hero.id);
      button.append(thumb(photoURL(i), file(i)));
      $("photoStrip").append(button);
    }
    $("photoStrip")
      .querySelector("[aria-pressed=true]")
      ?.scrollIntoView({ block: "nearest", inline: "center" });
    slides = [slide(hero.id)];
    drawSlides();
    drawSequence();
    refresh(true);
  }
  async function refresh(initial) {
    if (!hero || !$("photoAdjust").reportValidity()) return;
    const seq = ++sequence;
    const query = new URLSearchParams({
      collection: $("photoVideos").value,
      offset: $("photoOffset").value,
      correction: $("photoAdjust").value || "0",
    });
    message("Szukam ujęć…");
    $("photoClips").replaceChildren();
    try {
      const data = await api("photos/" + hero.id + "?" + query);
      if (seq !== sequence || !panel.open) return;
      if (data.revision !== hero.revision)
        return message("Zmieniono zdjęcie. Odśwież bibliotekę.");
      response = data;
      $("photoTiming").textContent = data.has_time
        ? "Strefa dotyczy zdjęć bez zapisanego przesunięcia UTC. Korekta dodaje minuty do zegara aparatu."
        : "Brak daty zdjęcia. Szukam po podobieństwie obrazu.";
      $("photoClips").replaceChildren(...data.clips.map(candidate));
      if (!data.clips.length)
        $("photoClips").textContent =
          "Brak dopasowań. Sprawdź kolekcję i strefę czasową.";
      if (initial) {
        if (!clips.length && data.clips.length) {
          const c = data.clips[0];
          clips = [part(c, c.lines[0])];
          drawSequence();
        }
        if (slides.length === 1) autoAlbum();
        versions();
      }
      message("");
    } catch {
      if (seq === sequence) message("Nie udało się odczytać dopasowań.");
    }
  }
  function play(clip) {
    player.hidden = false;
    player.pause();
    player.muted = !clip.speech;
    const start = clip.start_ms / 1000;
    player.ontimeupdate = () => {
      if (player.currentTime >= start + clip.frames / 30) player.pause();
    };
    player.onloadedmetadata = () => {
      player.currentTime = start;
    };
    player.src = "/video/" + clip.asset;
    player.play().catch(() => {});
    player.scrollIntoView({ block: "center" });
  }
  const part = (c, l) => ({
    asset: c.asset,
    start_ms: (l || c).start_ms,
    frames: (l || c).frames,
    speech: !!l,
    text: l?.text || "Przebitka bez dźwięku",
    focus: 50,
  });
  function candidate(c) {
    const card = element("article", "");
    const gap =
      c.gap === null
        ? ""
        : c.gap === 0
          ? "W czasie zdjęcia"
          : clock(Math.abs(c.gap) * 1000) + (c.gap < 0 ? " przed" : " po");
    const box = element("div", "");
    box.append(
      element(
        "small",
        [label(item(c.asset)), gap, c.visual ? "Podobny obraz" : ""]
          .filter(Boolean)
          .join(" · "),
      ),
    );
    const select = document.createElement("select");
    select.setAttribute("aria-label", "Fragment " + c.asset);
    const choices = [...c.lines.map((l) => part(c, l)), part(c)];
    choices.forEach((v, i) =>
      select.add(new Option(clock(v.start_ms) + " · " + v.text, i)),
    );
    const line = element("p", choices[0].text);
    select.onchange = () =>
      (line.textContent = choices[select.selectedIndex].text);
    const controls = element("div", "");
    controls.className = "photoPair";
    controls.append(
      action("Odtwórz", () => play(choices[select.selectedIndex])),
      action("Dodaj do rolki", () => {
        const v = choices[select.selectedIndex];
        if (clips.length >= 6) return message("Wybierz do sześciu fragmentów.");
        if (
          clips.some(
            (i) =>
              i.asset === v.asset &&
              i.start_ms === v.start_ms &&
              i.frames === v.frames,
          )
        )
          return message("Ten fragment jest już w rolce.");
        clips.push({ ...v });
        message("");
        drawSequence();
        $("photoSequence").scrollIntoView({ block: "center" });
      }),
    );
    box.append(select, line, controls);
    card.append(
      thumb(c.moment ? "/moment/" + c.moment : "/image/" + c.asset),
      box,
    );
    return card;
  }
  function actions(list, index, update, first) {
    const bar = element("div", "");
    bar.className = "reorder";
    for (const [text, position] of [
      ["Wcześniej", index - 1],
      ["Później", index + 1],
      ["Usuń", -1],
    ]) {
      const b = action(text, () => {
        const [v] = list.splice(index, 1);
        if (position >= 0) list.splice(position, 0, v);
        update();
      });
      b.disabled =
        index < first ||
        (text !== "Usuń" && (position < first || position >= list.length));
      bar.append(b);
    }
    return bar;
  }
  function range(data, redraw) {
    const slider = document.createElement("input");
    slider.type = "range";
    slider.min = 0;
    slider.max = 100;
    slider.value = data.focus;
    slider.setAttribute("aria-label", "Położenie kadru");
    slider.oninput = () => {
      data.focus = Number(slider.value);
      redraw();
    };
    return slider;
  }
  function drawSequence() {
    const total = clips.reduce((n, c) => n + c.frames, 0);
    $("photoSequence").replaceChildren(
      ...clips.map((c, index) => {
        const row = element("article", "");
        const box = element("div", "");
        const clip = document.createElement("video");
        clip.muted = true;
        clip.playsInline = true;
        clip.preload = "metadata";
        const proof = document.createElement("canvas");
        proof.width = 180;
        proof.height = 320;
        const update = () => {
          if (clip.readyState < 2) return;
          const w = Math.min(clip.videoWidth, (clip.videoHeight * 9) / 16);
          const h = Math.min(clip.videoHeight, (clip.videoWidth * 16) / 9);
          const left = Math.max(
            0,
            Math.min(
              clip.videoWidth - w,
              (clip.videoWidth * c.focus) / 100 - w / 2,
            ),
          );
          proof
            .getContext("2d")
            .drawImage(
              clip,
              left,
              (clip.videoHeight - h) / 2,
              w,
              h,
              0,
              0,
              180,
              320,
            );
        };
        clip.onloadedmetadata = () => {
          clip.currentTime = c.start_ms / 1000 + c.frames / 60;
        };
        clip.onseeked = update;
        clip.src = "/video/" + c.asset;
        const preview = action("", () => play(c));
        preview.className = "clipFrame";
        preview.setAttribute("aria-label", "Odtwórz wybrany fragment");
        preview.append(proof);
        box.append(
          element(
            "small",
            index +
              1 +
              " · " +
              clock(c.start_ms) +
              " · " +
              (c.frames / 30).toFixed(1) +
              " s",
          ),
          element("p", c.text),
          range(c, update),
          actions(clips, index, drawSequence, 0),
        );
        row.append(preview, box);
        return row;
      }),
    );
    $("storyLength").textContent =
      total > 1650
        ? "Skróć sekwencję do 55 s"
        : clips.length +
          (clips.length === 1
            ? " ujęcie"
            : clips.length >= 2 && clips.length <= 4
              ? " ujęcia"
              : " ujęć") +
          " + zdjęcie · " +
          (total / 30 + 4).toFixed(1) +
          " s";
    $("photoRender").disabled =
      busy || !clips.length || total > 1650 || !$("photoTitle").value.trim();
  }
  function slide(id) {
    return { photo: ref(item(id)), fill: false, focus: 50 };
  }
  function autoAlbum() {
    slides = (response?.suggested || [hero.id]).filter(item).map(slide);
    drawSlides();
  }
  function drawSlides() {
    $("slides").replaceChildren(
      ...slides.map((s, index) => {
        const row = element("article", "");
        const canvas = document.createElement("canvas");
        canvas.width = 280;
        canvas.height = 350;
        const img = new Image();
        const redraw = () => {
          if (!img.naturalWidth) return;
          const ctx = canvas.getContext("2d");
          const scale = (s.fill ? Math.max : Math.min)(
            280 / img.naturalWidth,
            350 / img.naturalHeight,
          );
          const w = img.naturalWidth * scale,
            h = img.naturalHeight * scale,
            at = s.fill ? s.focus / 100 : 0.5;
          ctx.fillStyle = "#f5f3ee";
          ctx.fillRect(0, 0, 280, 350);
          ctx.drawImage(img, (280 - w) * at, (350 - h) * at, w, h);
        };
        img.onload = redraw;
        img.src = photoURL(item(s.photo.id));
        const box = element("div", "");
        const mode = document.createElement("select");
        mode.setAttribute("aria-label", "Kadr slajdu " + (index + 1));
        mode.add(new Option("Pełne zdjęcie", "fit"));
        mode.add(new Option("Wypełnij 4:5", "fill"));
        mode.value = s.fill ? "fill" : "fit";
        const slider = range(s, redraw);
        slider.hidden = !s.fill;
        mode.onchange = () => {
          s.fill = mode.value === "fill";
          slider.hidden = !s.fill;
          redraw();
        };
        box.append(
          element(
            "small",
            (index ? String(index + 1).padStart(2, "0") : "01 · Okładka") +
              " · " +
              label(item(s.photo.id)),
          ),
          mode,
          slider,
        );
        if (index) box.append(actions(slides, index, drawSlides, 1));
        row.append(canvas, box);
        return row;
      }),
    );
    const remaining = photos.filter(
      (i) => !slides.some((s) => s.photo.id === i.id),
    );
    $("slideChoice").replaceChildren(
      ...remaining.map((i) => new Option(file(i), i.id)),
    );
    $("slideAdd").disabled = !remaining.length || slides.length >= 10;
    $("albumRender").disabled = busy || slides.length < 2;
  }
  function versions() {
    $("photoVersions").replaceChildren(
      ...response.albums.map(({ album, id }) => {
        const group = element("div", "");
        const link = element(
          "a",
          "Pobierz ZIP · " + album.slides.length + " zdjęć",
        );
        link.href = "/album/" + id + "/carousel.zip";
        link.download = "cinebase-" + id.slice(0, 7) + ".zip";
        const strip = element("div", "");
        strip.className = "albumThumbs";
        album.slides.forEach((_, n) => {
          const src =
            "/album/" + id + "/" + String(n + 1).padStart(2, "0") + ".jpg";
          const a = element("a", "");
          a.href = src;
          a.target = "_blank";
          a.append(thumb(src, "Slajd " + (n + 1)));
          strip.append(a);
        });
        group.append(link, element("p", album.caption), strip);
        return group;
      }),
    );
  }
  async function publish(isAlbum) {
    if (busy || !response) return;
    const seq = sequence;
    busy = true;
    $("photoRender").disabled = $("albumRender").disabled = true;
    message(isAlbum ? "Przygotowuję pliki JPEG…" : "Trwa montaż na Macu…");
    try {
      const body = isAlbum
        ? { cover: hero.id, caption: $("albumCaption").value, slides }
        : {
            photo: ref(hero),
            collection: $("photoVideos").value,
            name: $("photoTitle").value.trim(),
            clips: clips.map(({ asset, start_ms, frames, focus, speech }) => ({
              asset,
              start_ms,
              frames,
              focus,
              speech,
            })),
          };
      const result = await api(isAlbum ? "carousels" : "photo-story", body);
      if (seq !== sequence || !panel.open) return;
      message("");
      if (isAlbum) {
        response.albums = [
          result,
          ...response.albums.filter((a) => a.id !== result.id),
        ];
        versions();
        $("photoVersions").scrollIntoView({ block: "center" });
      } else {
        $("storyResult").hidden = false;
        $("storyResult").replaceChildren(
          action("Obejrzyj montaż", () => showCuts(null, result.slug)),
        );
        await showCuts(null, result.slug);
      }
    } catch (error) {
      if (seq === sequence)
        message(
          error.status === 409
            ? "Zmieniono materiał lub trwa inny eksport. Odśwież bibliotekę i spróbuj ponownie."
            : "Eksport się nie udał. Sprawdź materiały i nazwę montażu.",
        );
    } finally {
      busy = false;
      drawSequence();
      drawSlides();
    }
  }
  function linkedPhoto() {
    const match = location.hash.match(/^#(album|photo)-(\d+)$/);
    if (!match) return;
    const i = item(Number(match[2]));
    if (i?.kind === "photo" && /\.jpe?g$/i.test(i.path)) {
      start(i);
      view(match[1] === "album");
    }
  }
  window.addEventListener("hashchange", linkedPhoto);
  if (state.items.length) linkedPhoto();
  else window.addEventListener("cinebase-loaded", linkedPhoto, { once: true });
  $("photoOpen").onclick = () => start();
  $("fromPhoto").onclick = () => start(visible[current].item);
  $("photoChoice").onchange = (e) => choose(item(Number(e.target.value)));
  $("photoVideos").onchange = () => {
    clips = [];
    drawSequence();
    refresh(false);
  };
  $("photoOffset").onchange = $("photoAdjust").onchange = () => refresh(false);
  $("photoTitle").oninput = () => {
    $("photoRender").disabled =
      busy ||
      !clips.length ||
      !$("photoTitle").value.trim() ||
      clips.reduce((n, c) => n + c.frames, 0) > 1650;
  };
  $("photoReel").onclick = () => view(false);
  $("photoAlbum").onclick = () => view(true);
  $("photoClose").onclick = () => panel.close();
  panel.onclose = () => {
    sequence++;
    player.pause();
    player.removeAttribute("src");
    player.load();
  };
  $("autoAlbum").onclick = autoAlbum;
  $("slideAdd").onclick = () => {
    slides.push(slide(Number($("slideChoice").value)));
    drawSlides();
  };
  $("photoRender").onclick = () => publish(false);
  $("albumRender").onclick = () => publish(true);
})();
