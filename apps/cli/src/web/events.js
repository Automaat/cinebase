"use strict";

function approvedLabels(source) {
  return Object.values(source.labels)
    .filter(label => label?.value && label.confidence === null)
    .map(label => label.value);
}

function labelEditor(source, data, save) {
  const box = element("details", "");
  box.id = "labels-" + source.asset;
  const summary = approvedLabels(source);
  if (Object.values(source.labels).some(l => l?.confidence != null))
    summary.push("Do sprawdzenia");
  box.append(element("summary", summary.join(" · ") || "Oznacz gatunek i miejsce"));
  box.ontoggle = () => {
    if (!box.open || box.childElementCount > 1) return;
    fillLabels(box, source, data, save);
  };
  return box;
}

function fillLabels(box, source, data, save) {
  for (const [kind, title, choices] of [
    ["species", "Gatunek", data.species],
    ["place", "Typ miejsca", data.places],
  ]) {
    const label = source.labels[kind];
    const score = label?.confidence;
    const status = score != null
      ? "Propozycja · " + label.value + " · przewaga " + score.toLocaleString("pl-PL", { maximumFractionDigits: 3 })
      : label?.value ? "Zatwierdzono · " + label.value : "Nie ustalono";
    const form = element("form", "");
    const select = element("select", "");
    select.setAttribute("aria-label", title);
    select.add(new Option("Nie ustalono", ""));
    for (const choice of choices) select.add(new Option(choice, choice));
    select.value = label?.value || "";
    form.append(select, element("button", "Zatwierdź"));
    form.onsubmit = e => {
      e.preventDefault();
      save(source.asset, { op: "label", kind, value: select.value || null });
    };
    box.append(element("strong", title), element("small", status), form);
  }
  box.append(element("small", "Większa przewaga oznacza pewniejszą podpowiedź modelu. Miejsca obserwacji zwierząt ukrywamy na mapie."));
}

function eventMap(points, numbers) {
  const box = element("details", "");
  box.append(element("summary", "Prywatna mapa · północ u góry"));
  const svg = (tag, attrs) => {
    const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    return node;
  };
  const map = svg("svg", { viewBox: "0 0 320 160", role: "img", "aria-label": "Położenie ujęć według numeru miejsca" });
  const marked = new Set();
  for (const [id, x, y] of points) {
    map.append(svg("circle", { cx: x, cy: y, r: 2 }));
    const n = numbers.get(id);
    if (!n || marked.has(n)) continue;
    marked.add(n);
    const label = svg("text", { x, y: y - 6, "text-anchor": "middle" });
    label.textContent = n;
    map.append(label);
  }
  box.append(map, element("small", "Numery oznaczają miejsca. Kropki pokazują tylko ujęcia z GPS."));
  return box;
}

async function loadEvents(request) {
  const panel = $("eventPanel");
  const url = "events/" + state.trip.id;
  const refresh = action("Odśwież", () => reload());
  let data;
  try {
    data = await api(url);
  } catch {
    if (request === sequence && state.events)
      panel.replaceChildren(element("p", "Nie udało się pobrać wydarzeń."), refresh);
    return;
  }
  if (request !== sequence || !state.events || data.trip !== state.trip.id) return;
  if (!data.events.length) {
    panel.replaceChildren(element("p", "Brak zindeksowanych filmów i zdjęć JPEG."));
    return;
  }
  const items = new Map(state.items.map(i => [i.id, i]));
  const sources = data.events.flatMap(e => e.sources);
  if (sources.some(s => !items.has(s.asset))) {
    panel.replaceChildren(element("p", "Zmieniono zawartość wyjazdu."), refresh);
    return;
  }
  const places = new Map();
  const cameras = new Map();
  const labels = new Map();
  for (const s of sources) {
    if (s.place && !places.has(s.place)) places.set(s.place, places.size + 1);
    const key = JSON.stringify([s.collection, s.camera]);
    const name = [s.collection, s.camera].filter(Boolean).join(" · ");
    cameras.set(key, { name, source: s });
    labels.set(s.asset, name);
  }
  const time = ms => ms == null ? "Bez godziny" :
    new Date(ms + data.offset * 60000).toISOString().slice(11, 19);
  const wasOpen = new Set([...panel.querySelectorAll("details[open]")].map(d => d.id));
  const parts = [];
  async function save(asset, edit) {
    if (state.trip?.id !== data.trip || !state.events) return;
    try {
      await api(url, { revision: data.revision, asset, edit });
      if (state.trip?.id !== data.trip || !state.events) return;
      await render();
      toast("Zapisano");
    } catch (e) {
      toast(e.status === 409 ? "Oś czasu się zmieniła. Sprawdź dane." : "Nie udało się zapisać.");
      if (state.trip?.id === data.trip && state.events) reload();
    }
  }
  function editor(label, value, submit, numeric = false) {
    const form = element("form", "");
    const input = element("input", "");
    input.setAttribute("aria-label", label);
    input.value = value;
    input.placeholder = label;
    if (numeric) {
      input.type = "number";
      input.min = -86400;
      input.max = 86400;
      input.required = true;
    } else input.maxLength = 80;
    form.append(input, element("button", "Zapisz"));
    form.onsubmit = e => {
      e.preventDefault();
      submit(numeric ? input.valueAsNumber : input.value);
    };
    return form;
  }
  const clocks = element("details", "");
  clocks.id = "eventClocks";
  clocks.append(element("summary", "Korekta zegarów"), element("p",
    "Dodaj lub odejmij sekundy na osi wydarzeń (±86 400). Wpisz 0, by przywrócić czas z pliku."));
  for (const { name, source } of cameras.values()) {
    clocks.append(element("strong", name), editor("Sekundy · " + name, source.correction,
      seconds => save(source.asset, { op: "clock", seconds }), true));
  }
  parts.push(clocks);
  const search = element("input", "");
  search.type = "search";
  search.id = "eventLabelSearch";
  search.placeholder = "Szukaj w zatwierdzonych etykietach";
  search.setAttribute("aria-label", search.placeholder);
  search.value = $("eventLabelSearch")?.value || "";
  const empty = element("p", "Brak wydarzeń z taką etykietą.");
  const filters = [];
  parts.push(search, empty);
  const gap = { quote: "wypowiedzi", broll: "przebitek", jpeg: "zdjęć JPEG" };
  let previous, day;
  for (const event of data.events) {
    if (previous !== event.day) {
      day = element("h2", dayLabel(event.day ?? "unknown", true));
      parts.push(day);
    }
    const block = element("details", "");
    block.id = "event-" + event.id;
    const heading = element("summary", "");
    heading.append(tripImage(items.get(event.id)));
    const text = element("div", "");
    const place = event.place ? "Miejsce " + places.get(event.place) : "";
    const name = event.name || event.activity || "Wydarzenie " + event.id;
    text.append(element("strong", name), element("small",
      [time(event.start_ms), place, "Ujęcia: " + event.sources.length].filter(Boolean).join(" · ")));
    text.append(element("small", event.gaps.length
      ? "Brak " + event.gaps.map(g => gap[g]).join(", ")
      : "Wypowiedź · przebitka · JPEG"));
    const approved = [...new Set(event.sources.flatMap(approvedLabels))];
    if (approved.length) text.append(element("small", approved.join(" · ")));
    heading.append(text);
    block.append(heading, editor("Nazwa wydarzenia", event.name || "",
      name => save(event.id, { op: "rename", name })));
    const merge = action("Połącz z poprzednim", () => save(event.id, { op: "merge" }));
    if (previous === event.day) block.append(merge);
    filters.push({ block, day, merge, approved });
    previous = event.day;
    for (const s of event.sources) {
      const row = element("div", "");
      row.className = "eventSource";
      const item = items.get(s.asset);
      function link(label, span) {
        return action(label, () => {
          visible = [entry(item, span)];
          openItem(0);
        });
      }
      const media = link([time(s.utc_ms), labels.get(s.asset), s.jpeg ? "JPEG" : "Film"].join(" · "));
      media.prepend(tripImage(item));
      row.append(media);
      if (s.scene || s.place) row.append(element("small",
        [s.scene, s.place ? "Miejsce " + places.get(s.place) : ""].filter(Boolean).join(" · ")));
      if (s.simultaneous.length)
        row.append(element("small", "Równocześnie: " + s.simultaneous.map(id => labels.get(id)).join(", ")));
      if (s.quote) row.append(link("„" + s.quote.text + "”", s.quote));
      if (s.broll) row.append(link("Przebitka · " + (s.broll.start_ms / 1000).toLocaleString("pl-PL") + " s", s.broll));
      row.append(labelEditor(s, data, save));
      if (s.asset !== event.id)
        row.append(action("Podziel tutaj", () => save(s.asset, { op: "split" })));
      block.append(row);
    }
    parts.push(block);
  }
  if (data.map.length) {
    const map = eventMap(data.map, places);
    map.id = "eventMap";
    parts.splice(1, 0, map);
  }
  search.oninput = () => {
    const query = search.value.trim().toLowerCase();
    for (const { day } of filters) day.hidden = true;
    empty.hidden = false;
    for (const { block, day, merge, approved } of filters) {
      block.hidden = !!query && !approved.some(label => label.includes(query));
      merge.hidden = !!query;
      if (!block.hidden) {
        day.hidden = false;
        empty.hidden = true;
      }
    }
  };
  search.oninput();
  panel.replaceChildren(...parts);
  for (const part of panel.querySelectorAll("details")) part.open = wasOpen.has(part.id);
}
