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
    queue = [],
    busy = false,
    album = false;
  const message = (text) => ($("photoNotice").textContent = text);
  const item = (id) => state.items.find((i) => i.id === id);
  const ref = (i) => ({ id: i.id, revision: i.revision });
  const reveal = () => ({
    viewfinder: $("finder").checked,
    shutter: $("shutter").checked,
    full: $("fullJpeg").checked,
    exif: $("showExif").checked,
  });
  const photoURL = (i) => "/image/" + i.id + "?v=" + (i.revision || "");
  const thumb = (src, alt = "") => {
    const img = new Image();
    img.loading = "lazy";
    img.alt = alt;
    img.src = src;
    return img;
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
    $("photoAlternates").hidden =
      album ||
      !response ||
      !hero.revision ||
      photos.filter((p) => p.revision).length < 2;
    player.pause();
  }
  function save() {
    if (!activeProject || !hero || !panel.open) return;
    editTimeline(
      album
        ? {
            kind: "album",
            slides: slides.map(({ photo, fill, focus }) => ({
              asset: photo.id,
              fill,
              focus,
            })),
            caption: $("albumCaption").value,
          }
        : {
            kind: "photo",
            hero: hero.id,
            clips,
            name: $("photoTitle").value,
            collection: $("photoVideos").value,
            offset: Number($("photoOffset").value),
            correction: Number($("photoAdjust").value),
            reveal: reveal(),
          },
    );
  }
  function start(chosen) {
    queue = [];
    $("batchStatus").textContent = "";
    drawQueue();
    photos = projectItems().filter(
      (i) => i.kind === "photo" && /\.jpe?g$/i.test(i.path),
    );
    $("photoChoice").replaceChildren(
      ...photos.map(
        (i) => new Option((i.revision ? "LR · " : "") + file(i), i.id),
      ),
    );
    const videos = unique(
      projectItems()
        .filter((i) => i.kind === "video")
        .map((i) => i.collection),
    );
    options(
      "photoVideos",
      videos,
      videos.find((v) => v.includes("pocket")) || videos[0],
    );
    $("photoOffset").value =
      state.trip?.offset ?? discoverOffset($("photoVideos").value);
    $("photoAdjust").value = 0;
    $("photoEmpty").hidden = !!photos.length;
    $("photoChoice").hidden = !photos.length;
    panel.showModal();
    panel.scrollTop = 0;
    view(activeProject?.kind === "album");
    const saved = savedEditor();
    const id = saved?.slides?.[0].asset ?? saved?.hero;
    choose(
      photos.find((p) => p.id === id) || chosen || photos[0],
      saved,
      !!activeProject?.timeline.draft.plan,
    );
  }
  function choose(photo, saved, restoringPlan = false) {
    sequence++;
    hero = photo;
    clips = [];
    slides = [];
    response = null;
    $("queueStory").disabled = $("photoRender").disabled = true;
    $("matchNotice").textContent = $("exposure").textContent = "";
    $("finder").checked = saved?.reveal?.viewfinder ?? false;
    $("shutter").checked = saved?.reveal?.shutter ?? false;
    $("fullJpeg").checked = saved?.reveal?.full ?? false;
    $("showExif").checked = saved?.reveal?.exif ?? false;
    $("fullJpeg").disabled = $("showExif").disabled = true;
    $("otherClips").open = false;
    $("storyResult").hidden = true;
    $("photoHero").hidden = !hero;
    $("photoStrip").replaceChildren();
    $("photoVersions").replaceChildren();
    $("albumCaption").value =
      activeProject?.kind === "album" ? activeProject.goal : "";
    $("photoTitle").value = activeProject?.title || "Zanim powstało to zdjęcie";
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
    if (saved?.kind === "album") {
      slides = saved.slides.map((s) => ({
        ...slide(s.asset),
        fill: s.fill,
        focus: s.focus,
      }));
      $("albumCaption").value = saved.caption;
    } else if (saved?.kind === "photo") {
      clips = structuredClone(saved.clips);
      $("photoTitle").value = saved.name;
      $("photoVideos").value = saved.collection;
      $("photoOffset").value = saved.offset;
      $("photoAdjust").value = saved.correction;
    }
    drawSlides();
    drawSequence();
    const initialize = !saved && !restoringPlan;
    if (initialize) save();
    refresh(initialize);
  }
  async function refresh(initial) {
    if (!hero || !$("photoAdjust").reportValidity()) return;
    const seq = ++sequence;
    const query = new URLSearchParams({
      ...projectScope(),
      ...(state.trip ? { trip: state.trip.id } : {}),
      collection: $("photoVideos").value,
      offset: $("photoOffset").value,
      correction: $("photoAdjust").value || "0",
    });
    message("Szukam ujęć…");
    response = null;
    $("queueStory").disabled = $("photoRender").disabled = true;
    const manual = projectItems().filter(
      (i) =>
        i.kind === "video" &&
        i.collection === $("photoVideos").value &&
        i.duration >= 1000 &&
        state.playable.includes(i.id),
    );
    $("manualVideo").replaceChildren(
      ...manual.map((i) => new Option(file(i), i.id)),
    );
    $("manualClip").disabled = !manual.length;
    $("photoClips").replaceChildren();
    try {
      const data = await api("photos/" + hero.id + "?" + query);
      if (seq !== sequence || !panel.open) return;
      if (data.revision !== hero.revision)
        return message("Zmieniono zdjęcie. Odśwież bibliotekę.");
      response = data;
      $("fullJpeg").disabled = !data.full && !$("fullJpeg").checked;
      $("showExif").disabled =
        !(data.exif && data.font) && !$("showExif").checked;
      $("exposure").textContent = [
        !data.full
          ? "Brak oryginalnego eksportu JPEG."
          : data.exif || "Brak parametrów ekspozycji.",
        data.exif && !data.font
          ? "Skonfiguruj czcionkę w ustawieniach reżysera."
          : "",
      ]
        .filter(Boolean)
        .join(" ");
      const alternates = photos.filter((p) => p.revision && p.id !== hero.id);
      $("photoAlternates").hidden =
        album || !hero.revision || !alternates.length;
      $("photoAlternate").replaceChildren(
        new Option(file(hero), hero.id),
        ...data.alternatives.map(
          (id) => new Option("Ten sam czas · " + file(item(id)), id),
        ),
        ...alternates
          .filter((p) => !data.alternatives.includes(p.id))
          .map((p) => new Option(file(p), p.id)),
      );
      $("matchNotice").textContent = data.ambiguous
        ? "Kilka podobnych ujęć. Sprawdź nagrania i wybierz fragment."
        : !data.has_time
          ? "Brak daty EXIF. Sprawdź dopasowanie obrazu."
          : "";
      if (!clips.length && (data.ambiguous || !data.clips.length || !initial))
        $("otherClips").open = true;
      $("photoTiming").textContent = data.has_time
        ? "Strefa dotyczy zdjęć bez zapisanego przesunięcia UTC. Korekta dodaje minuty do zegara aparatu."
        : "Brak daty zdjęcia. Szukam po podobieństwie obrazu.";
      if (data.clock_seconds)
        $("photoTiming").textContent +=
          " Korekta aparatu z podróży: " + data.clock_seconds + " s.";
      $("photoClips").replaceChildren(...data.clips.map(candidate));
      if (!data.clips.length)
        $("photoClips").textContent =
          "Brak dopasowań. Sprawdź kolekcję i strefę czasową.";
      if (initial) {
        if (!clips.length && data.clips.length && !data.ambiguous) {
          const c = data.clips[0];
          clips = [part(c)];
          drawSequence();
        }
        if (slides.length === 1) autoAlbum();
        save();
      }
      versions();
      drawSequence();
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
    focus: c.focus ?? 50,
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
        [
          label(item(c.asset)),
          gap,
          c.visual ? "Podobny obraz" : "",
          "Punkt dopasowania " + (c.match_ms / 1000).toFixed(3) + " s",
        ]
          .filter(Boolean)
          .join(" · "),
      ),
    );
    const select = document.createElement("select");
    select.setAttribute("aria-label", "Fragment " + c.asset);
    const choices = [part(c), ...c.lines.map((l) => part(c, l))];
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
        save();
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
        save();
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
      save();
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
          clip.currentTime = c.start_ms / 1000 + (c.frames - 1) / 30;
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
              (c.speech ? clock(c.start_ms) : "Bez dźwięku") +
              " · " +
              (c.frames / 30).toFixed(1) +
              " s",
          ),
          element("p", c.text),
          ...(c.speech ? [] : [timing(c, clip)]),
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
    $("queueStory").disabled = $("photoRender").disabled =
      busy ||
      !response ||
      !clips.length ||
      total > 1650 ||
      !$("photoTitle").value.trim();
  }
  function timing(c, video) {
    const field = element("label", "Początek w sekundach");
    const input = document.createElement("input");
    input.type = "number";
    input.min = 0;
    input.max =
      Math.max(0, item(c.asset).duration - Math.round((c.frames * 1000) / 30)) /
      1000;
    input.step = "0.001";
    input.value = c.start_ms / 1000;
    input.onchange = () => {
      if (!input.value || !input.reportValidity()) {
        input.value = c.start_ms / 1000;
        return;
      }
      c.start_ms = Math.round(Number(input.value) * 1000);
      video.currentTime = c.start_ms / 1000 + (c.frames - 1) / 30;
      save();
    };
    field.append(input);
    return field;
  }
  function slide(id) {
    return { photo: ref(item(id)), fill: false, focus: 50 };
  }
  function autoAlbum() {
    const ids = (response?.suggested || [hero.id]).filter((id) =>
      photos.some((p) => p.id === id),
    );
    if (activeProject?.kind === "album" && ids.length < 2)
      ids.push(
        ...photos
          .map((p) => p.id)
          .filter((id) => !ids.includes(id))
          .slice(0, 6),
      );
    slides = unique([hero.id, ...ids])
      .slice(0, 10)
      .map(slide);
    drawSlides();
    save();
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
          save();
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
  function story() {
    return {
      photo: ref(hero),
      collection: $("photoVideos").value,
      name: $("photoTitle").value.trim(),
      reveal: reveal(),
      clips: clips.map(({ asset, start_ms, frames, focus, speech }) => ({
        asset,
        start_ms,
        frames,
        focus,
        speech,
      })),
    };
  }
  function drawQueue() {
    $("storyQueue").replaceChildren(
      ...queue.map((entry, index) => {
        const row = element("div", "");
        const photo = item(entry.photo.id);
        const remove = action("Usuń", () => {
          queue.splice(index, 1);
          drawQueue();
        });
        remove.disabled = busy;
        row.append(
          thumb(photoURL(photo)),
          element("span", file(photo) + " · " + entry.name),
          remove,
        );
        return row;
      }),
    );
    $("renderBatch").disabled = busy || !queue.length;
    $("renderBatch").textContent = "Montuj serię (" + queue.length + ")";
  }
  $("queueStory").onclick = () => {
    if (busy || !response) return;
    const index = queue.findIndex((entry) => entry.photo.id === hero.id);
    if (index >= 0) queue[index] = story();
    else queue.push(story());
    $("batchStatus").textContent =
      index >= 0 ? "Zaktualizowano rolkę." : "Dodano rolkę.";
    drawQueue();
  };
  $("renderBatch").onclick = async () => {
    if (busy || !queue.length) return;
    busy = true;
    const batch = queue,
      query = projectQuery(),
      total = batch.length;
    const status = $("batchStatus");
    drawSequence();
    drawQueue();
    try {
      while (batch.length && batch === queue && panel.open) {
        status.textContent =
          "Montuję " + (total - batch.length + 1) + " z " + total + "…";
        await api("photo-story" + query, batch[0]);
        batch.shift();
        drawQueue();
      }
      if (batch === queue && !batch.length)
        status.textContent = "Gotowe. Rolki znajdziesz w projektach.";
    } catch {
      if (batch === queue)
        status.textContent =
          "Zatrzymano serię. Sprawdź pierwszą pozostałą rolkę i jej źródła.";
    } finally {
      busy = false;
      drawQueue();
      drawSequence();
    }
  };
  async function publish(isAlbum) {
    if (busy || !response) return;
    const seq = sequence;
    busy = true;
    $("photoRender").disabled = $("albumRender").disabled = true;
    message(isAlbum ? "Przygotowuję pliki JPEG…" : "Trwa montaż na Macu…");
    try {
      const body = isAlbum
        ? { cover: hero.id, caption: $("albumCaption").value, slides }
        : story();
      const result = await api(
        (isAlbum ? "carousels" : "photo-story") + projectQuery(),
        body,
      );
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
  projectEditors.album = projectEditors.photo = () => start();
  $("fromPhoto").onclick = () => start(visible[current].item);
  $("photoChoice").onchange = (e) => choose(item(Number(e.target.value)));
  $("photoAlternate").onchange = (e) => {
    choose(item(Number(e.target.value)), {
      kind: "photo",
      clips,
      reveal: reveal(),
      name: $("photoTitle").value,
      collection: $("photoVideos").value,
      offset: $("photoOffset").value,
      correction: $("photoAdjust").value,
    });
    save();
  };
  $("manualClip").onclick = () => {
    const video = item(Number($("manualVideo").value));
    if (!video || clips.length >= 6)
      return message("Wybierz do sześciu fragmentów.");
    clips.push(
      part({
        asset: video.id,
        start_ms: 0,
        frames: Math.min(90, Math.floor(video.duration * 0.03)),
      }),
    );
    drawSequence();
    save();
    $("photoSequence").scrollIntoView({ block: "center" });
  };
  $("finder").onchange = $("shutter").onchange = save;
  $("showExif").onchange = () => {
    if ($("showExif").checked) $("fullJpeg").checked = true;
    save();
  };
  $("fullJpeg").onchange = () => {
    if (!$("fullJpeg").checked) $("showExif").checked = false;
    save();
  };
  $("photoVideos").onchange = () => {
    clips = [];
    drawSequence();
    save();
    refresh(false);
  };
  $("photoOffset").onchange = $("photoAdjust").onchange = () => {
    save();
    refresh(false);
  };
  $("albumCaption").oninput = save;
  $("photoTitle").oninput = () => {
    save();
    $("queueStory").disabled = $("photoRender").disabled =
      busy ||
      !response ||
      !clips.length ||
      !$("photoTitle").value.trim() ||
      clips.reduce((n, c) => n + c.frames, 0) > 1650;
  };
  $("photoReel").onclick = () => view(false);
  $("photoAlbum").onclick = () => view(true);
  $("photoClose").onclick = () => panel.close();
  panel.onclose = () => {
    sequence++;
    queue = [];
    player.pause();
    player.removeAttribute("src");
    player.load();
  };
  $("autoAlbum").onclick = autoAlbum;
  $("slideAdd").onclick = () => {
    slides.push(slide(Number($("slideChoice").value)));
    drawSlides();
    save();
  };
  $("photoRender").onclick = () => publish(false);
  $("albumRender").onclick = () => publish(true);
})();
