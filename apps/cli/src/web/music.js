"use strict";

let musicCuts = [],
  musicJob,
  currentMix,
  musicRequest = 0;
function prepareMusic(cuts) {
  musicCuts = cuts;
  currentMix = null;
  const request = ++musicRequest;
  $("scoreTrack").replaceChildren();
  api("music")
    .then((names) => {
      if (request !== musicRequest) return;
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
  $("scorePanel").hidden =
    slug.startsWith("graphics-") || (!info && !select.options.length);
  select.hidden = $("scoreMake").hidden =
    !!cut?.music || !select.options.length;
  toggle.hidden = !info;
  toggle.textContent = cut?.music ? "Posłuchaj oryginału" : "Posłuchaj miksu";
  $("scoreMake").disabled = !!musicJob;
  $("scoreInfo").textContent = musicJob
    ? "Trwa miksowanie. Gotowa wersja trafi do Projektów."
    : info
      ? [
          cut?.music ? "Miks" : "Oryginał",
          info.track,
          info.bpm ? info.bpm + " BPM" : "Bez stałego rytmu",
          "Cięcia do rytmu · " + info.aligned,
          info.ducked ? "Muzyka ściszona pod głosem" : "",
        ]
          .filter(Boolean)
          .join("  /  ")
      : "Dopasuj przebitki do rytmu i ścisz muzykę pod głosem.";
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
$("scoreMake").onclick = async () => {
  if (musicJob) return;
  const source = $("revision").value,
    track = $("scoreTrack").value;
  musicJob = source;
  refreshMusic(source);
  let error;
  try {
    const job = await api("music", { source, track });
    musicCuts = await waitForEdit(job);
    if ($("screening").open && $("revision").value === source)
      switchCut(musicCuts.find((c) => c.slug === job.id));
  } catch (e) {
    error =
      e.status === 409
        ? "Trwa inny render. Spróbuj ponownie po zakończeniu."
        : "Nie udało się przygotować miksu.";
  } finally {
    musicJob = null;
    refreshMusic($("revision").value);
    if (error) $("scoreInfo").textContent = error;
  }
};
function routeCut() {
  const match = location.hash.match(/^#cut-([A-Za-z0-9_-]+)$/);
  if (match) showCuts(null, match[1]);
}
window.addEventListener("hashchange", routeCut);
if (state.items.length) routeCut();
else window.addEventListener("cinebase-loaded", routeCut, { once: true });
