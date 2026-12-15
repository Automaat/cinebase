"use strict";

function backupSummary(backup) {
  if (!backup.enabled) return "Kopie zapasowe wyłączone. Włącz harmonogram w Studio.";
  const seconds = backup.ageSeconds;
  const age = seconds === null ? "Brak udanej kopii."
    : "Ostatnia kopia: " + (seconds < 60 ? "przed chwilą"
      : seconds < 3600 ? Math.floor(seconds / 60) + " min temu"
      : seconds < 86400 ? Math.floor(seconds / 3600) + " godz. temu"
      : Math.floor(seconds / 86400) + " d temu") + ".";
  if (backup.failed) return age + " Błąd kopii. Sprawdź dziennik Studio i wolne miejsce.";
  return age + (backup.running ? " Trwa tworzenie kopii." : "");
}

function digestCard(group) {
  const card = element("article", "");
  const line = (text) => card.append(element("p", text));
  card.append(element("h3", group.name));
  const sources = group.sources;
  const total = (key) => sources.reduce((n, s) => n + (s.imports?.[key] ?? 0), 0);
  line("Import z NAS dzisiaj: " + total("today") + " · Łącznie: " + total("ready"));
  if (total("manifests")) line("Gotowe partie z manifestu: " + total("manifests"));
  const failed = total("failed"), retries = total("retries");
  line("Błędy zadań: " + (failed + retries));
  if (retries) line("Ponów w terminalu zadania z manifestu: " + retries + ".");
  const names = (test) => sources.filter(test).map((s) => s.name).join(", ");
  const offline = names((s) => s.active && s.imports?.online === false);
  const inactive = names((s) => !s.active && s.imports?.nas);
  const empty = names((s) => s.empty);
  if (!sources.length) line("Dodaj źródła w ustawieniach wyjazdu.");
  if (offline) line("Podłącz ponownie: " + offline);
  if (inactive) line("Włącz obserwowanie NAS: " + inactive);
  if (empty) line("Brak materiałów w bibliotece: " + empty);
  if (sources.some((s) => s.active && s.imports?.online == null))
    line("Sprawdzam połączenie z NAS…");
  if (group.trip) {
    line("Wydarzenia: " + group.events + " · Ze zdjęciem: " + group.jpeg +
      " · Z wypowiedzią: " + group.quote + " · Z przebitką: " + group.broll);
    const link = element("a", group.events ? "Sprawdź relację" : "Otwórz wyjazd");
    link.href = "#trip-" + group.trip + (group.events ? "/events" : "");
    link.addEventListener("click", () => {
      $("tripDigest").open = false;
    });
    card.append(link);
  } else {
    line("Przypisz zaimportowane materiały do wyjazdu w widoku Wyjazdy.");
  }
  if (sources.some((s) => s.active)) {
    card.append(action(failed ? "Sprawdź i ponów import" : "Sprawdź import", async () => {
      await refreshImports();
      if ($("imports").hidden) return toast("Sprawdź połączenie ze Studio.");
      $("imports").open = true;
      $("imports").querySelector("summary").focus();
    }));
  }
  return card;
}

function initDigest() {
  const panel = $("tripDigest"), status = $("digestStatus");
  const delivery = {
    disabled: "Powiadomienia tylko w Studio.",
    waiting: "Oczekiwanie na pierwsze sprawdzenie.",
    quiet: "Cisza nocna. Powiadomienia wstrzymane.",
    sent: "Powiadomienie przekazane do ntfy.",
    failed: "Brak potwierdzenia z ntfy. Studio ponowi próbę.",
    unsaved: "Powiadomienie wysłane. Studio ponowi zapis potwierdzenia. Sprawdź wolne miejsce i dostęp do katalogu.",
    unavailable: "Nie można przygotować powiadomienia. Sprawdź czas systemowy i dostęp do katalogu.",
  };
  let request, snapshot;
  async function refresh() {
    request?.abort();
    if (!panel.open || document.hidden) return;
    const controller = new AbortController();
    request = controller;
    const timer = setTimeout(() => controller.abort(), 15000);
    try {
      if (!snapshot) status.textContent = "Wczytuję podsumowanie…";
      const response = await fetch("/api/digest", { signal: controller.signal });
      if (!response.ok) throw Error();
      const data = await response.json();
      if (request !== controller) return;
      status.textContent = [data.date, backupSummary(data.backup), delivery[data.delivery]].join(" · ");
      const next = JSON.stringify(data.groups);
      if (next === snapshot) return;
      $("digestGroups").replaceChildren(...data.groups.map(digestCard));
      if (!data.groups.length) $("digestGroups").append(element("p", "Utwórz wyjazd lub podłącz źródło NAS."));
      snapshot = next;
    } catch {
      if (request === controller && panel.open)
        status.textContent = "Brak połączenia ze Studio. " +
          (snapshot ? "Wyświetlam ostatnie dane. " : "") + "Ponowię próbę.";
    } finally {
      clearTimeout(timer);
    }
  }
  panel.addEventListener("toggle", refresh);
  window.addEventListener("online", refresh);
  document.addEventListener("visibilitychange", refresh);
  setInterval(refresh, 30000);
}
initDigest();
