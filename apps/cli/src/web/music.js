"use strict";

function mixSummary(q) {
  if (!q) return ["Brak aktualnego raportu. Zmontuj ponownie."];
  if (q.intentional_silence) return ["Plan bez dźwięku · cisza zgodna z montażem."];
  return [
    (q.integrated_lufs?.toFixed(1) ?? "—") + " LUFS · szczyt " + (q.true_peak_dbtp?.toFixed(1) ?? "—") + " dBTP",
    q.integrated_lufs === null ? "Za krótki lub zbyt cichy sygnał do oceny głośności." : "",
    q.off_target ? "Sprawdź poziomy. Cel " + q.target_lufs + " LUFS ±3." : "",
    q.peak_risk ? "Za mały zapas. Obniż szczyty do −1 dBTP lub niżej." : "",
    "Ocena orientacyjna. Muzyka może maskować mowę. Sprawdź słowa na słuch.",
  ].filter(Boolean);
}
function warningText({ start, end }, reasons) {
  const advice = {
    wind: "Wiatr · włącz filtr",
    noise: "Szum · porównaj odszumianie",
    hum: "Buczenie · sprawdź inny dubel",
    clipping: "Przesterowanie · sprawdź źródło i poziomy",
    ambiguous: "Niepewna czytelność · odsłuchaj głos",
    silence: "Cisza · sprawdź wyciszenie i cięcia",
    no_audio: "Brak ścieżki · sprawdź źródła",
  };
  return (start / 30).toFixed(2) + "–" + (end / 30).toFixed(2) + " s · " +
    reasons.map(r => advice[r] ?? "Powtórz analizę").join(" / ");
}
function showMix(data) {
  const q = data.mix_quality, profile = data.speech_cleanup;
  $("mixSummary").textContent = mixSummary(q).join("\n");
  $("mixCompare").hidden = !data.comparison;
  const list = $("mixWarnings");
  list.replaceChildren();
  function add(label, range, reasons) {
    const button = action(label + " · " + warningText(range, reasons), () => {
      comparison.stop();
      preview.currentTime = Math.max(0, range.start / 30 - 0.3);
      preview.play().catch(() => {});
    });
    button.type = "button";
    list.append(button);
  }
  for (const w of q?.warnings ?? []) add("Miks", w, [w.reason]);
  function strength(percent) {
    return profile?.state === "ready" && percent ? "AI " + percent + "%" : "bez AI";
  }
  data.events.forEach(({ speech, at, quality }, i) => {
    if (speech) {
      const score = quality?.clarity;
      list.append(element("p", "Głos od " + (at / 30).toFixed(2) + " s · " +
        strength(profile?.events?.[i]) + " · czytelność źródła " +
        (score == null ? "nieznana" : Math.round(score * 100) + "%")));
    }
    for (const w of quality?.warnings ?? []) {
      const reasons = w.reasons.filter(r => speech || r !== "ambiguous");
      if (reasons.length) add("Źródło", w, reasons);
    }
  });
  if (data.sound.voice) list.append(element("p", "Narracja · " + strength(profile?.voice)));
}

const comparison = (() => {
  let context, buffers, selected, request;
  const buttons = [$("mixDry"), $("mixWet")];
  function select(side) {
    selected = side;
    buttons.forEach((b, i) => {
      b.setAttribute("aria-pressed", String(i === side));
      buffers?.[i].gain.setTargetAtTime(i === side ? 1 : 0, context.currentTime, 0.005);
    });
  }
  function stop() {
    request?.abort();
    request = buffers = null;
    context?.close().catch(() => {});
    context = null;
    select(null);
    $("mixStop").hidden = true;
    $("mixStatus").textContent = "";
  }
  async function listen(side) {
    if (narration.busy()) return;
    select(side);
    if (request) return;
    preview.pause();
    const start = preview.ended ? 0 : Math.max(0, Math.min(soundOptions.frames - 1, Math.floor(preview.currentTime * 30)));
    const current = request = new AbortController();
    $("mixStop").hidden = false;
    $("mixStatus").textContent = "Wyrównuję głośność…";
    try {
      context = new AudioContext();
      await context.resume();
      const response = await fetch("/api/sound/" + encodeURIComponent(soundSlug) + "/compare", {
        method: "POST", headers: { "Content-Type": "application/json", "X-Cinebase": "1" },
        body: JSON.stringify({ start }), signal: current.signal,
      });
      if (!response.ok) throw Error();
      const pcm = new Int16Array(await response.arrayBuffer());
      if (request !== current) return;
      const samples = pcm.length / 4;
      const sources = buttons.map((_, side) => {
        const source = context.createBufferSource();
        source.buffer = context.createBuffer(2, samples, 48000);
        for (let ch = 0; ch < 2; ch++) {
          const channel = source.buffer.getChannelData(ch);
          for (let i = 0; i < samples; i++)
            channel[i] = pcm[2 * (side * samples + i) + ch] / 32768;
        }
        source.loop = true;
        return source;
      });
      buffers = sources.map((source, i) => {
        const level = context.createGain();
        level.gain.value = i === selected ? 1 : 0;
        source.connect(level).connect(context.destination);
        return level;
      });
      const when = context.currentTime + 0.03;
      sources.forEach(source => source.start(when));
      $("mixStatus").textContent = "Pętla " + (start / 30).toFixed(2) + "–" +
        (start / 30 + samples / 48000).toFixed(2) + " s";
    } catch {
      if (request !== current) return;
      stop();
      $("mixStatus").textContent = "Odsłuch niedostępny. Sprawdź wersję i spróbuj ponownie.";
    }
  }
  buttons.forEach((button, i) => button.onclick = () => listen(i));
  $("mixStop").onclick = stop;
  $("screening").addEventListener("close", stop);
  for (const id of ["voiceRecord", "voicePlay", "voiceRetake"]) $(id).addEventListener("click", stop);
  for (const id of ["soundDesk", "finishTools"])
    $(id).addEventListener("toggle", () => { if (!$(id).open) stop(); });
  for (const event of ["play", "seeking"]) preview.addEventListener(event, stop);
  return { stop };
})();

let musicCuts = [],
  musicJob,
  currentMix,
  musicRequest = 0;
function prepareMusic(cuts) {
  window.generatedAudio?.reset();
  comparison.stop();
  narration.reset();
  musicCuts = cuts;
  currentMix = null;
  const request = ++musicRequest;
  $("scoreTrack").replaceChildren();
  soundSlug = null;
  api("music")
    .then((names) => {
      if (request !== musicRequest) return;
      $("scoreTrack").add(new Option("Bez nowej muzyki", ""));
      for (const name of names) $("scoreTrack").add(new Option(name, name));
      refreshMusic($("revision").value);
    })
    .catch(() => {});
}
function refreshMusic(slug) {
  const cut = musicCuts.find((c) => c.slug === slug);
  const mixes = musicCuts.filter((c) => c.music?.source === slug);
  currentMix = cut?.music
    ? cut
    : mixes.find((c) => c.slug === currentMix?.slug) || mixes[0];
  const info = currentMix?.music;
  const toggle = $("scoreSwitch");
  const select = $("scoreTrack");
  $("scorePanel").hidden = slug.startsWith("graphics-");
  if (slug !== soundSlug) {
    window.generatedAudio?.reset();
    comparison.stop();
    soundSlug = null;
    narration.reset();
  }
  $("soundMake").disabled = !!musicJob || narration.busy();
  if ($("soundDesk").open && !$("scorePanel").hidden)
    loadSound(slug);
  select.hidden = $("scoreMake").hidden =
    !!cut?.music || select.options.length <= 1;
  toggle.hidden = !info;
  toggle.textContent = cut?.music ? "Posłuchaj oryginału" : "Posłuchaj miksu";
  $("scoreMake").disabled = !!musicJob || !select.value;
  $("scoreInfo").textContent = musicJob
    ? "Trwa miksowanie. Gotowa wersja trafi do Projektów."
    : info
      ? [
          cut?.music ? "Miks" : "Oryginał",
          info.track,
          info.bpm ? info.bpm + " BPM" : "",
          info.aligned ? "Cięcia do rytmu · " + info.aligned : "",
          info.ducked ? "Muzyka ściszona pod głosem" : "",
        ]
          .filter(Boolean)
          .join("  /  ")
      : select.hidden ? "" : "Dodaj muzykę, aby dopasować przebitki do rytmu i ściszyć utwór pod głosem.";
}
function switchCut(cut) {
  if (!cut) return;
  if (!revisions.some((c) => c.slug === cut.slug)) {
    revisions.push(cut);
    $("revision").add(new Option(cut.name, cut.slug));
  }
  const format = $("formats").querySelector('button[aria-pressed="true"]').id;
  $("revision").value = cut.slug;
  $("saveSrt").href = "/cut/" + cut.slug + "/speech.srt";
  chapters(cut);
  screen(format, true);
}
$("scoreSwitch").onclick = () =>
  switchCut(
    currentMix?.slug === $("revision").value
      ? musicCuts.find((c) => c.slug === currentMix.music.source)
      : currentMix,
  );
async function waitForEdit(job) {
  while (job.status !== "ready") {
    await new Promise((resolve) => setTimeout(resolve, 2000));
    const status = await api("direction/runs");
    if (status.failed === job.id) throw Error();
    if (status.running !== job.id) break;
  }
  const cuts = await api("cuts");
  if (!cuts.some((c) => c.slug === job.id)) throw Error();
  return cuts;
}
$("scoreTrack").onchange = () => refreshMusic($("revision").value);
$("scoreMake").onclick = () => makeMix({});
async function makeMix(options) {
  if (musicJob) return;
  const source = $("revision").value,
    track = $("scoreTrack").hidden ? "" : $("scoreTrack").value;
  musicJob = source;
  refreshMusic(source);
  let error;
  try {
    const job = await api("music", { source, track, ...options });
    musicCuts = await waitForEdit(job);
    if ($("screening").open && $("revision").value === source && !narration.busy())
      switchCut(musicCuts.find((c) => c.slug === job.id));
  } catch (e) {
    error =
      e.status === 409
        ? "Trwa inny render. Spróbuj ponownie po zakończeniu."
        : "Miks nie powstał. Sprawdź źródła i model lub wyłącz odszumianie AI. Poprzednia wersja pozostała bez zmian.";
  } finally {
    musicJob = null;
    refreshMusic($("revision").value);
    if (error) $("scoreInfo").textContent = error;
  }
}
let soundSlug, soundFrame, soundOptions;
$("speechCleanup").onchange = () => {
  const manual = $("speechCleanup").value === "manual";
  $("speechAmount").hidden = !manual;
  $("speechStrength").disabled = !manual;
  $("speechStrength").required = manual;
};
$("soundDesk").ontoggle = () => {
  if ($("soundDesk").open) loadSound($("revision").value);
};
async function loadSound(slug) {
  if (!slug || slug === soundSlug) return;
  soundSlug = slug;
  $("soundStatus").textContent = "Wczytywanie dźwięku…";
  $("soundForm").hidden = true;
  try {
    const data = await api("sound/" + encodeURIComponent(slug));
    if (slug !== soundSlug) return;
    soundOptions = data;
    narration.load(data);
    const cleanup = data.sound.cleanup;
    const speech = data.sound.voice || data.events.some((event) => event.speech);
    $("speechCleanup").value = cleanup?.strength ? "manual" : (cleanup ?? (speech ? "off" : "auto"));
    $("speechStrength").value = cleanup?.strength ?? 75;
    $("speechCleanup").onchange();
    $("speechResult").textContent = ({
      ready: "W tej wersji odszumiono mowę lokalnie.",
      clean: "Mowa była czysta. Pominięto odszumianie.",
      missing_model: "Brak modelu AI. Zachowano oryginalny dźwięk.",
      invalid_model: "Błędna suma kontrolna modelu. Zachowano oryginalny dźwięk.",
      unavailable_runtime: "Nie udało się uruchomić modelu. Zachowano oryginalny dźwięk.",
    })[data.speech_cleanup?.state] ?? (speech ? "AI wyłączone w tej wersji." : "Brak ścieżki mowy.");
    showMix(data);
    $("soundStatus").textContent = "";
    $("soundCleanup").hidden = $("soundHandles").hidden = !data.events.length;
    $("isolate").disabled = !data.events.some((event) => event.speech);
    for (const id of ["wind", "denoise", "isolate"])
      $(id).checked = data.sound[id];
    $("soundLevel").value = String(data.sound.target_lufs ?? "");
    $("soundEvent").replaceChildren();
    data.events.forEach((event, i) => {
      const type = event.speech ? "Głos" : "Dźwięk";
      $("soundEvent").add(new Option(type + " · " + (event.at / 30).toFixed(2) + " s", i));
    });
    updateHandles();
    $("soundHints").replaceChildren();
    for (const hint of data.hints) {
      const type = hint.kind === "pause" ? "Pauza" : "Powtórka";
      const button = element("button", type + " · " + (hint.start / 30).toFixed(1) + "–" + (hint.end / 30).toFixed(1) + " s");
      button.type = "button";
      button.onclick = () => {
        preview.currentTime = Math.max(0, hint.start / 30 - 0.4);
        preview.play().catch(() => {});
      };
      $("soundHints").append(button);
    }
    $("soundHints").hidden = !data.hints.length;
    $("soundFiles").hidden = !data.files.length;
    for (const id of ["soundBed", "soundEffect"]) {
      $(id).replaceChildren(new Option("Brak", ""));
      for (const file of data.files) $(id).add(new Option(file, file));
    }
    setEffectTime();
    $("soundForm").hidden = false;
    window.generatedAudio?.load(data.frames);
  } catch {
    if (slug !== soundSlug) return;
    soundSlug = null;
    $("soundStatus").textContent = "Nie udało się odczytać danych dźwięku.";
  }
}
function updateHandles() {
  const event = soundOptions.events[$("soundEvent").selectedIndex];
  if (!event) return;
  for (const [id, max] of [["soundLead", event.lead], ["soundTail", event.tail]]) {
    $(id).value = 0;
    $(id).max = max;
    $(id).disabled = !max;
  }
}
$("soundEvent").onchange = updateHandles;
function setEffectTime() {
  const cut = musicCuts.find((c) => c.slug === soundSlug);
  soundFrame = Math.min(cut.frames - 1, Math.round(preview.currentTime * 30));
  $("soundTime").textContent = "Początek efektu · " + (soundFrame / 30).toFixed(2) + " s";
}
$("soundHere").onclick = setEffectTime;
$("soundForm").onsubmit = (e) => {
  e.preventDefault();
  if (soundSlug !== $("revision").value || narration.busy()) return;
  const frames = soundOptions.source_frames;
  const layers = [...soundOptions.sound.layers];
  if ($("soundBed").value)
    layers.push({ file: $("soundBed").value, ambient: true, at_frame: 0, frames, gain_db: -22 });
  if ($("soundEffect").value) {
    let at = soundFrame;
    let offset = 0;
    for (const { source, output } of soundOptions.timing) {
      if (at < output) {
        at = Math.min(source - 1, Math.round((at * source) / output));
        break;
      }
      at -= output;
      offset += source;
    }
    const start = offset + at;
    layers.push({ file: $("soundEffect").value, at_frame: start, frames: frames - start, gain_db: -10 });
  }
  const lead = Number($("soundLead").value);
  const tail = Number($("soundTail").value);
  makeMix({
    ...(window.generatedAudio?.track() ? { track: window.generatedAudio.track() } : {}),
    sound: {
      cleanup: $("speechCleanup").value === "manual"
        ? { strength: Number($("speechStrength").value) }
        : $("speechCleanup").value,
      wind: $("wind").checked,
      denoise: $("denoise").checked,
      isolate: $("isolate").checked,
      target_lufs: Number($("soundLevel").value) || null,
      layers,
      voice: narration.edit(),
    },
    handles: soundOptions.events.length && (lead || tail)
      ? { event: $("soundEvent").selectedIndex, lead, tail }
      : null,
  });
};
function routeCut() {
  const match = location.hash.match(/^#cut-([A-Za-z0-9_-]+)$/);
  if (match) showCuts(null, match[1]);
}
window.addEventListener("hashchange", routeCut);
if (state.items.length) routeCut();
else window.addEventListener("cinebase-loaded", routeCut, { once: true });
