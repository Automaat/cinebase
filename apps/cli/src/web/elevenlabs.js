"use strict";

window.generatedAudio = (() => {
  const panel = $("elevenDesk"), form = $("elevenForm"), player = $("elevenPlayer");
  const kind = $("elevenKind"), prompt = $("elevenPrompt"), seconds = $("elevenSeconds");
  const choices = $("elevenChoices"), message = $("elevenMessage");
  let cutMs, epoch = 0, quote, library = [], track = "", busy = false;

  function invalidate() {
    ++epoch;
    quote = null;
    $("elevenConfirm").hidden = true;
    $("elevenQuote").textContent = "";
    message.textContent = "";
  }
  function limits() {
    const music = kind.value === "music";
    seconds.min = music ? 3 : 0.5;
    seconds.max = music ? 600 : 30;
    seconds.value = music ? cutMs / 1000 : 2;
    $("elevenExample").hidden = !music;
    $("elevenHint").textContent = (music
      ? "Długość montażu lub 3–600 s · do 4100 znaków."
      : "0,5–30 s · do 450 znaków.") +
      " Zmień numer wariantu, aby zamówić kolejną wersję. W opisie pomiń dane prywatne.";
  }
  function spec() {
    return { kind: kind.value, prompt: prompt.value.trim(),
      duration_ms: Math.round(Number(seconds.value) * 1000),
      variant: Number($("elevenVariant").value) };
  }
  function label(item) {
    return (item.kind === "music" ? "Podkład" : "Efekt") + " · " +
      item.duration_ms / 1000 + " s · wariant " + item.variant + " · " + item.id.slice(0, 6);
  }
  function stop() {
    player.pause();
    invalidate();
  }
  function select() {
    player.pause();
    const item = library.find(v => v.id === choices.value);
    if (item) player.src = "/api/elevenlabs/audio/" + item.id;
    else player.removeAttribute("src");
  }
  async function refresh(id) {
    const current = ++epoch;
    try {
      const data = await api("elevenlabs");
      if (current !== epoch) return;
      $("elevenStatus").textContent = data.enabled
        ? "Pozostało " + data.remaining + " z " + data.daily_limit + " prób do północy UTC."
        : data.reason === "missing_key" ? "Tryb lokalny. Generowanie wymaga --elevenlabs-key-file."
        : data.reason === "missing_ffmpeg" ? "Generowanie wyłączone. Sprawdź, czy Studio może uruchomić FFmpeg."
        : "Generowanie wyłączone. Sprawdź prywatny plik klucza i cache.";
      form.hidden = !data.enabled;
      library = data.variants.filter(v => v.state === "cached");
      choices.replaceChildren(...library.map(v => new Option(label(v), v.id)));
      if (library.some(v => v.id === id)) choices.value = id;
      $("elevenLibrary").hidden = !library.length;
      select();
    } catch (e) {
      if (current !== epoch) return;
      form.hidden = true;
      $("elevenStatus").textContent = e.status === 403
        ? "Generowanie dostępne tylko na komputerze z lokalnym Studio."
        : "Nie odczytano biblioteki. Sprawdź prywatny cache.";
    }
  }
  function result(item) {
    message.textContent = item.state === "cached"
      ? "Wariant dostępny lokalnie. Odsłuch i użycie są bezpłatne."
      : "Próba już zapisana. Odśwież listę i sprawdź zużycie w ElevenLabs. Nie ponawiam zakupu.";
    return refresh(item.id);
  }
  form.oninput = invalidate;
  kind.onchange = () => { invalidate(); limits(); };
  $("elevenExample").onclick = () => {
    invalidate();
    prompt.value = "Surowy, przestrzenny ambient. Subtelne organiczne odgłosy wody i lodu, dużo miejsca na głos. Bez wokalu, triumfalnego finału ani stockowych klasków.";
  };
  form.onsubmit = async e => {
    e.preventDefault();
    if (busy) return;
    invalidate();
    const request = spec(), current = epoch;
    if (!request.prompt || [...request.prompt].length > (request.kind === "music" ? 4100 : 450)) {
      message.textContent = "Sprawdź długość opisu.";
      return;
    }
    try {
      const item = await api("elevenlabs/prepare", request);
      if (current !== epoch) return;
      if (item.state !== "confirmation_required") return result(item);
      quote = { spec: request, id: item.id, confirm_cost: true };
      $("elevenQuote").textContent = label(item) + "\n" + request.prompt +
        "\nElevenLabs otrzyma ten opis i parametry. Generowanie zużywa kredyty według Twojego planu. Sprawdź cenę i limit na koncie przed wysłaniem.";
      $("elevenConfirm").hidden = false;
    } catch (e) {
      if (current === epoch) message.textContent = e.status === 429
        ? "Wyczerpano dzienny limit prób." : "Sprawdź parametry, klucz, FFmpeg i dostęp do cache.";
    }
  };
  $("elevenPay").onclick = async () => {
    const order = quote;
    if (!order || busy || JSON.stringify(spec()) !== JSON.stringify(order.spec)) return;
    invalidate();
    const current = epoch;
    busy = $("elevenPrepare").disabled = true;
    message.textContent = "Generowanie… Wynik znajdziesz na liście lokalnej.";
    try {
      const item = await api("elevenlabs/generate", order);
      if (current === epoch) await result(item);
    } catch (e) {
      if (current === epoch) message.textContent = e.status === 429
        ? "Trwa inne generowanie lub osiągnięto dzienny limit."
        : "Brak potwierdzenia. Odśwież listę i sprawdź zużycie kredytów w ElevenLabs. Nie ponawiam żądania.";
    } finally {
      busy = $("elevenPrepare").disabled = false;
    }
  };
  $("elevenClear").onclick = () => {
    track = "";
    $("elevenClear").hidden = true;
  };
  $("elevenUse").onclick = () => {
    const item = library.find(v => v.id === choices.value);
    if (!item || narration.busy() || musicJob || soundSlug !== $("revision").value) return;
    stop();
    if (item.kind === "music") {
      track = item.file;
      $("elevenClear").hidden = false;
      $("elevenClear").textContent = label(item) + " · Cofnij wybór podkładu";
    } else {
      const effect = $("soundEffect");
      if (![...effect.options].some(o => o.value === item.file))
        effect.add(new Option(label(item), item.file));
      effect.value = item.file;
      $("soundFiles").hidden = false;
      setEffectTime();
    }
    message.textContent = "Wybrano do miksu. Użyj „Utwórz wersję do odsłuchu”, aby zapisać osobną wersję.";
  };
  choices.onchange = select;
  $("elevenReload").onclick = () => { invalidate(); return refresh(choices.value); };
  panel.ontoggle = () => panel.open ? refresh(choices.value) : stop();
  player.onplay = () => {
    if (narration.busy()) return player.pause();
    comparison.stop();
    preview.pause();
  };
  for (const id of ["voiceRecord", "voicePlay", "mixDry", "mixWet"])
    $(id).addEventListener("click", () => player.pause());
  for (const id of ["soundDesk", "finishTools"])
    $(id).addEventListener("toggle", () => { if (!$(id).open) stop(); });
  preview.addEventListener("play", () => player.pause());
  $("screening").addEventListener("close", stop);
  function reset() {
    stop();
    $("elevenClear").onclick();
    panel.hidden = form.hidden = $("elevenLibrary").hidden = true;
    library = [];
    select();
  }
  return {
    reset, track: () => track,
    load(frames) {
      reset();
      cutMs = Math.round(frames * 1000 / 30);
      limits();
      panel.hidden = false;
      if (panel.open) refresh();
    },
  };
})();
