"use strict";

async function voiceWave(file) {
  if (!file.size || file.size > 64 * 1024 * 1024) throw Error();
  const context = new OfflineAudioContext(1, 1, 48000);
  const buffer = await context.decodeAudioData(await file.arrayBuffer());
  const frames = Math.floor(buffer.length / 1600);
  if (!frames || buffer.duration > 600 || buffer.numberOfChannels > 2) throw Error();
  const bytes = frames * 3200;
  const wav = new DataView(new ArrayBuffer(44 + bytes));
  function tag(offset, name) {
    for (let i = 0; i < name.length; i++) wav.setUint8(offset + i, name.charCodeAt(i));
  }
  tag(0, "RIFF");
  wav.setUint32(4, bytes + 36, true);
  tag(8, "WAVEfmt ");
  wav.setUint32(16, 16, true);
  wav.setUint16(20, 1, true);
  wav.setUint16(22, 1, true);
  wav.setUint32(24, 48000, true);
  wav.setUint32(28, 96000, true);
  wav.setUint16(32, 2, true);
  wav.setUint16(34, 16, true);
  tag(36, "data");
  wav.setUint32(40, bytes, true);
  const left = buffer.getChannelData(0);
  const right = buffer.numberOfChannels === 2 ? buffer.getChannelData(1) : left;
  for (let i = 0; i < bytes / 2; i++) {
    const value = Math.max(-1, Math.min(1, (left[i] + right[i]) / 2));
    wav.setInt16(44 + i * 2, Math.round(32767 * value), true);
  }
  return wav.buffer;
}

const narration = (() => {
  const record = $("voiceRecord"), file = $("voiceFile"), take = $("voiceTake");
  const start = $("voiceStart"), at = $("voiceAt"), length = $("voiceLength");
  const gain = $("voiceGain"), play = $("voicePlay"), status = $("voiceStatus");
  const supported = window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.MediaRecorder;
  const fields = [start, at, length, gain];
  const seconds = (frame) => (frame / 30).toFixed(2);
  let data, pending, recording, audition, permission;

  function controls() {
    record.textContent = recording ? "Zatrzymaj i zapisz" : "Nagraj od tego miejsca";
    record.disabled = !supported || (pending && !recording);
    $("voiceRetake").disabled = pending || !supported;
    file.disabled = take.disabled = play.disabled = $("voiceHere").disabled = pending;
    $("soundMake").disabled = pending || !!musicJob;
    for (const field of fields) field.disabled = pending || !take.value;
  }
  function stopPlay() {
    audition?.close();
    audition = null;
    play.textContent = "Odsłuchaj głos";
  }
  function reset() {
    recording?.stop();
    data = null;
    permission = null;
    stopPlay();
    pending = false;
    status.textContent = "";
  }
  function edit() {
    if (!take.value) return null;
    return {
      source: data.source, take: take.value, start_frame: Number(start.value),
      at_frame: Number(at.value), frames: Number(length.value), gain_db: Number(gain.value),
    };
  }
  function bounds() {
    stopPlay();
    const item = data.takes.find((item) => item.id === take.value);
    if (!item) return;
    start.max = item.frames - 1;
    at.max = data.frames - 1;
    length.max = Math.min(item.frames - Number(start.value), data.frames - Number(at.value));
    if (Number(length.max) > 0 && Number(length.value) > Number(length.max))
      length.value = length.max;
    $("voiceTime").textContent =
      "Film · " + seconds(at.value) + "–" + seconds(Number(at.value) + Number(length.value)) + " s · 30 kl./s";
  }
  function select(id) {
    stopPlay();
    take.value = id;
    const item = data.takes.find((item) => item.id === take.value);
    $("voiceEdit").hidden = !item;
    controls();
    if (!item) return;
    const saved = data.sound.voice;
    const settings = saved?.take === item.id ? saved : item;
    start.value = settings.start_frame ?? 0;
    at.value = Math.min(settings.at_frame, data.frames - 1);
    length.value = settings.frames;
    gain.value = settings.gain_db ?? 0;
    bounds();
  }
  function addChoice(item, index) {
    take.add(new Option("Próba " + (index + 1) + " · " + seconds(item.frames) + " s", item.id));
  }
  function choices(id) {
    take.replaceChildren(new Option("Bez narracji", ""));
    data.takes.forEach(addChoice);
    select(id);
  }
  function load(options) {
    reset();
    data = options;
    status.textContent = supported ? "" : "Mikrofon niedostępny. Wczytaj plik dźwiękowy.";
    choices(data.sound.voice?.take ?? "");
  }
  function position() {
    return Math.min(data.frames - 1, Math.round(preview.currentTime * 30));
  }
  function valid() {
    return fields.every((field) => field.reportValidity());
  }
  async function save(session, blob, frame) {
    // A cut switch ends the recording, but the take belongs to its original cut.
    if (data === session) {
      pending = true;
      controls();
      status.textContent = "Zapisywanie próby…";
    }
    try {
      const body = await voiceWave(blob);
      const response = await fetch("/api/voice/" + session.source + "?at_frame=" + frame, {
        method: "POST", headers: { "Content-Type": "audio/wav", "X-Cinebase": "1" }, body,
      });
      if (!response.ok) throw Error();
      const item = await response.json();
      if (data !== session) {
        if (data?.source === session.source && !data.takes.some((v) => v.id === item.id)) {
          data.takes.push(item);
          addChoice(item, data.takes.length - 1);
        }
        return;
      }
      if (!data.takes.some((v) => v.id === item.id)) data.takes.push(item);
      choices(item.id);
      status.textContent = "Próba zapisana. Sprawdź początek i długość.";
    } catch {
      if (data === session)
        status.textContent = "Nie zapisano próby. Sprawdź połączenie i plik audio (mono lub stereo, do 10 min i 64 MB).";
      else toast("Nie udało się zapisać próby narracji.");
    } finally {
      if (data === session) {
        pending = false;
        controls();
      }
    }
  }
  async function capture(frame) {
    const session = data;
    const request = permission = {};
    stopPlay();
    preview.pause();
    pending = true;
    controls();
    status.textContent = "Zezwól na dostęp do mikrofonu.";
    let stream;
    const release = () => stream?.getTracks().forEach((track) => track.stop());
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      if (request !== permission) return release();
      const recorder = new MediaRecorder(stream);
      const chunks = [];
      const muted = preview.muted;
      const interruptions = ["ended", "pause", "seeking", "emptied", "waiting"];
      let timer, started = false;
      function stop() {
        if (recording?.stop !== stop) return;
        recording = null;
        clearTimeout(timer);
        for (const event of interruptions) preview.removeEventListener(event, stop);
        preview.pause();
        preview.muted = muted;
        if (started && recorder.state !== "inactive") recorder.stop();
        if (!started) {
          pending = false;
          status.textContent = "";
        }
        release();
        controls();
      }
      recorder.ondataavailable = (event) => chunks.push(event.data);
      recorder.onstop = () => {
        stop();
        save(session, new Blob(chunks, { type: recorder.mimeType }), frame);
      };
      preview.currentTime = frame / 30;
      permission = null;
      recording = { stop };
      preview.muted = true;
      status.textContent = "Uruchamianie podglądu…";
      controls();
      try {
        await preview.play();
        if (recording?.stop !== stop) return;
        recorder.start();
        started = true;
        for (const event of interruptions) preview.addEventListener(event, stop);
      } catch {
        if (recording?.stop !== stop) return;
        stop();
        status.textContent = "Nie można rozpocząć nagrywania. Sprawdź film lub wczytaj plik.";
        return;
      }
      timer = setTimeout(stop, (session.frames - frame) * 1000 / 30);
      status.textContent = "Nagrywanie… Zatrzymaj, aby zachować próbę.";
    } catch {
      release();
      if (session !== data || permission !== request) return;
      permission = null;
      pending = false;
      controls();
      status.textContent = "Brak dostępu do mikrofonu. Wczytaj plik lub sprawdź uprawnienia.";
    }
  }
  record.onclick = () => recording ? recording.stop() : capture(position());
  $("voiceRetake").onclick = () => {
    if (valid()) capture(Number(at.value));
  };
  file.onchange = () => {
    const blob = file.files[0];
    file.value = "";
    if (!blob) return;
    stopPlay();
    return save(data, blob, position());
  };
  take.onchange = () => select(take.value);
  for (const field of fields) field.oninput = bounds;
  $("voiceHere").onclick = () => {
    at.value = position();
    bounds();
  };
  play.onclick = async () => {
    if (audition) return stopPlay();
    if (!valid()) return;
    preview.pause();
    const voice = edit();
    let context;
    try {
      context = audition = new AudioContext();
      play.textContent = "Zatrzymaj odsłuch";
      await context.resume();
      const res = await fetch("/api/voice/" + voice.source + "/" + voice.take);
      if (!res.ok) throw Error();
      const buffer = await context.decodeAudioData(await res.arrayBuffer());
      if (audition !== context) return;
      const source = context.createBufferSource(), level = context.createGain();
      source.buffer = buffer;
      level.gain.value = 10 ** (voice.gain_db / 20);
      source.connect(level).connect(context.destination);
      source.onended = () => { if (audition === context) stopPlay(); };
      source.start(0, voice.start_frame / 30, voice.frames / 30);
    } catch {
      if (context === audition || !context) {
        stopPlay();
        status.textContent = "Nie udało się odtworzyć próby.";
      }
    }
  };
  for (const id of ["voiceDesk", "soundDesk", "finishTools"])
    $(id).addEventListener("toggle", () => {
      if (!$(id).open) {
        if (permission) {
          permission = null;
          pending = false;
          status.textContent = "";
          controls();
        }
        recording?.stop();
        stopPlay();
      }
    });
  window.addEventListener("pagehide", () => {
    reset();
    $("soundDesk").open = false;
    soundSlug = null;
  });
  return { load, edit, reset, busy: () => pending };
})();
