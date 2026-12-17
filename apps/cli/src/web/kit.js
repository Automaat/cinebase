"use strict";

const kitScreen = (() => {
  const fields = $("kitFields"),
    output = $("kitResult"),
    canvas = $("kitCover"),
    approval = $("kitApproval");
  const hints = {
    unlocked: "Zablokuj całą oś czasu i wybierz „Montuj zapisaną wersję”.",
    stale: "Oś czasu lub źródła się zmieniły. Sprawdź projekt i zmontuj nową wersję.",
    missing: "Brak materiału. Przywróć pliki podglądu, gotowe zdjęcia JPEG i dźwięk.",
    damaged: "Plik jest uszkodzony lub zmieniony. Zmontuj nową wersję i sprawdź FFmpeg.",
    format: "Nieprawidłowe proporcje obrazu. Zmontuj ponownie wybrany format.",
    timing: "Długość filmu nie zgadza się z osią czasu. Sprawdź cięcia i tempo.",
    soundTiming: "Sprawdź długość i synchronizację miksu. Zmontuj film ponownie.",
    captions: "Popraw kolejność i czas zapisanych napisów PL i EN.",
    cover: "Wybierz inną klatkę okładki w odtwarzaczu.",
    copy: "Dodaj od 1 do 5 tytułów, opis i od 1 do 30 tagów. Skróć długie wpisy.",
    privateCopy: "Usuń prywatne dane, współrzędne, ścieżki i linki z opisu, tytułów lub tagów.",
    privateTitle: "Usuń prywatne dane z plansz, map lub tytułów ujęć i zmontuj ponownie.",
    privatePl: "Usuń prywatne dane z polskich napisów i zapisz ścieżkę.",
    privateEn: "Usuń prywatne dane z angielskich napisów i zapisz ścieżkę.",
    checkText: "Sprawdź, czy liczby i nazwy w tekstach nie zdradzają dokładnego miejsca ani prywatnych danych.",
    silent: "Film bez dźwięku. Jeśli to pomyłka, sprawdź poziomy i wyciszenie miksu.",
    noPl: "Brak napisów PL. W razie potrzeby zapisz polską ścieżkę.",
    noEn: "Brak napisów EN. W razie potrzeby zapisz angielską ścieżkę.",
    fast: "Krótkie lub szybkie napisy. Wydłuż czas albo skróć tekst.",
    crop: "Sprawdź ostrość, jasność i krawędzie kadru. W razie potrzeby popraw zbliżenie.",
    graphics: "Sprawdź dane zdjęć, tytuły i mapy. Usuń szczegóły zdradzające miejsce.",
  };
  let slug, landscape, checked, generation = 0;
  function reset() {
    generation++;
    checked = null;
    fields.disabled = false;
    canvas.hidden = approval.hidden = true;
    output.textContent = "";
  }
  fields.oninput = reset;
  $("trackDesk").addEventListener("close", reset);
  $("screening").addEventListener("close", reset);

  async function submit(request) {
    const current = ++generation;
    fields.disabled = true;
    output.textContent = request.approval ? "Pakuję…" : "Sprawdzam obraz, dźwięk i tekst…";
    try {
      const response = await fetch("/api/kits/" + slug, {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Cinebase": "1" },
        body: JSON.stringify(request),
      });
      if (current !== generation) return;
      if (!response.ok) throw Error(response.status);
      if (request.approval && response.headers.get("content-type") === "application/zip") {
        const blob = await response.blob();
        if (current !== generation) return;
        const link = document.createElement("a");
        link.href = URL.createObjectURL(blob);
        link.download = "cinebase.zip";
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 60000);
        reset();
        output.textContent = "Pakiet gotowy. Nic nie opublikowano.";
        return;
      }
      const result = await response.json();
      if (current !== generation) return;
      if (result.error) {
        reset();
        output.textContent = hints[result.error];
        return;
      }
      const image = await createImageBitmap(
        new Blob([Uint8Array.from(atob(result.cover), (c) => c.charCodeAt(0))], { type: "image/jpeg" }),
      );
      if (current !== generation) {
        image.close();
        return;
      }
      canvas.width = image.width;
      canvas.height = image.height;
      canvas.getContext("2d").drawImage(image, 0, 0);
      image.close();
      output.textContent = [
        "Film " + (landscape ? "16:9" : "9:16") + " · okładka z klatki " + request.frame,
        "Napisy PL: " + result.pl + " · EN: " + result.en,
        ...(result.mix_quality ? mixSummary(result.mix_quality) : []),
        ...(result.mix_quality?.warnings ?? []).map(w => warningText(w, [w.reason])),
        ...result.warnings.map((w) => "• " + hints[w]),
      ].join("\n");
      checked = { ...request, approval: result.approval };
      canvas.hidden = approval.hidden = false;
    } catch (error) {
      if (current !== generation) return;
      reset();
      if (error.message === "429")
        output.textContent = "Studio jest zajęte. Spróbuj ponownie za chwilę.";
      else if (error.message === "409")
        output.textContent = "Wersja zmieniona. Ponownie sprawdź film i napisy.";
      else
        output.textContent = "Nie udało się przygotować pakietu. Sprawdź połączenie i spróbuj ponownie.";
    } finally {
      if (current === generation) fields.disabled = false;
    }
  }

  $("kitCheck").onclick = () => {
    reset();
    preview.pause();
    const cut = revisions.find((c) => c.slug === slug);
    const split = (id, sep) => $(id).value.split(sep).map((s) => s.trim()).filter(Boolean);
    return submit({
      landscape,
      frame: Math.min(cut.frames - 1, Math.floor(preview.currentTime * 30)),
      copy: {
        titles: split("kitTitles", "\n"),
        description: $("kitDescription").value.trim(),
        tags: split("kitTags", ","),
      },
    });
  };
  $("kitDownload").onclick = () => checked && submit(checked);

  return (selected, format) => {
    reset();
    if (slug !== selected) {
      for (const id of ["kitTitles", "kitDescription", "kitTags"]) $(id).value = "";
      $("kit").open = false;
    }
    slug = selected;
    landscape = format === "landscape";
    fields.hidden = !slug.startsWith("timeline-");
    $("kitHint").textContent = fields.hidden
      ? hints.unlocked
      : "Czysty MP4 " + (landscape ? "16:9" : "9:16") +
        ", okładka JPEG, zapisane napisy SRT i teksty. Usuwamy metadane i rozdziały. Niczego nie publikujemy.";
  };
})();
