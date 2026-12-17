import React, {useEffect, useLayoutEffect, useRef, useState} from 'react';
import {createRoot} from 'react-dom/client';
import {Overlay} from './templates.tsx';
import {parse, type Request} from './request.ts';

const names = {
  LocationIntro: 'Tytuł miejsca', BehindTheShot: 'Za kadrem', PhotoReveal: 'Odbitka',
  ExposureSettings: 'Ekspozycja', ContactSheet: 'Stykówka', BeforeAfter: 'Przed i po',
  TravelRoute: 'Trasa', KineticCaptions: 'Napisy', Progress: 'Pasek postępu',
};
type Design = {
  composition: keyof typeof names; color: Request['color']; start: number; end: number;
  location?: string; serif?: boolean; route?: string; note?: string;
  shot?: number; before?: number; after?: number; shots?: number[];
};
type Projection = {version: number; fps: number; frames: number; props: unknown; fingerprint: string; renderer: boolean};
type Options = {
  selected?: Design; shots: number;
  preview: (design: Design) => Promise<Projection>;
  background: () => Promise<{url: string}>;
  save: (choice: {design: Design; fingerprint: string}) => void;
};

function errorText(error: unknown) {
  return (error as {status?: number})?.status === 409
    ? 'Projekt zmieniony. Zamknij i otwórz go ponownie.'
    : 'Sprawdź zakres, zdjęcia JPEG, nazwę trasy lub dostępność napisów.';
}

function Tile({design, index, frame, selected, choose, preview, save, movie}: {
  design: Design; index: number; frame: number; selected: boolean; choose: () => void;
  preview: Options['preview']; save: Options['save']; movie: string;
}) {
  const box = useRef<HTMLDivElement>(null);
  const video = useRef<HTMLVideoElement>(null);
  const [scale, setScale] = useState(0);
  const [result, setResult] = useState<{design: Design; data: Projection; request: Request}>();
  const [failure, setFailure] = useState<{design: Design; message: string}>();
  const letter = 'ABC'[index];
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => setScale(entry.contentRect.width / 720));
    observer.observe(box.current!);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    let live = true;
    const timer = setTimeout(async () => {
      try {
        const data = await preview(design);
        if (!live) return;
        if (data.version !== 1) throw Error();
        const request = parse({...data.props as object, fps: data.fps,
          width: 720, height: 1280, frames: design.end - design.start});
        setResult({design, data, request});
      } catch (error) {
        if (live) setFailure({design, message: errorText(error)});
      }
    }, 240);
    return () => { live = false; clearTimeout(timer); };
  }, [design, preview]);
  function seek() {
    if (video.current?.readyState) video.current.currentTime = (frame + 0.5) / 30;
  }
  useLayoutEffect(seek, [frame, movie]);
  const current = result?.design === design ? result : null;
  const message = failure?.design === design ? failure.message : 'Wczytuję…';
  return <article>
    <button type="button" aria-pressed={selected} onClick={choose} className="openingTile">
      <strong>{letter} · {names[design.composition]}</strong>
      <div className="openingScreen" ref={box} aria-hidden="true">
        {movie && <video ref={video} muted playsInline src={movie} onLoadedMetadata={seek}/>}
        <div style={{position: 'absolute', inset: 0, width: 720, height: 1280,
          transformOrigin: 'top left', transform: 'scale(' + scale + ')'}}>
          {current && <Overlay request={current.request} frame={frame - design.start}/>}
        </div>
      </div>
      <span>{design.start}–{design.end} kl. · {design.color === 'amber' ? 'złoty' : 'biały'}
        {design.composition === 'LocationIntro' && (design.serif ? ' · szeryfowy' : ' · prosty')}</span>
    </button>
    <small role="status">{current ? (!current.data.renderer ? 'Renderer niedostępny' : '') : message}</small>
    <button type="button" disabled={!current}
      onClick={() => current && save({design, fingerprint: current.data.fingerprint})}>
      Zapisz {letter}
    </button>
  </article>;
}

function Compare({options, frames}: {options: Options; frames: number}) {
  const initial: Design = options.selected ?? {composition: 'LocationIntro', color: 'amber',
    location: 'Pierwsze światło', start: 0, end: Math.min(60, frames)};
  const [items, setItems] = useState<Design[]>([initial, {...initial,
    color: initial.color === 'amber' ? 'white' : 'amber',
    ...(initial.composition === 'LocationIntro' ? {serif: !initial.serif} : {}),
    end: initial.start + Math.max(1, Math.round((initial.end - initial.start) * 0.65))}]);
  const [index, select] = useState(0);
  const [frame, scrub] = useState(initial.start);
  const [movie, setMovie] = useState('');
  const [status, setStatus] = useState('');
  const design = items[index];
  const {composition, start, end, color} = design;
  const replace = (next: Design) => setItems(items.map((item, i) => i === index ? next : item));
  const update = (patch: Partial<Design>) => replace({...design, ...patch});
  function change(kind: Design['composition']) {
    const base = {composition: kind, start, end, color};
    switch (kind) {
      case 'LocationIntro': return replace({...base, location: 'Pierwsze światło'});
      case 'TravelRoute': return replace({...base, route: ''});
      case 'BehindTheShot': return replace({...base, shot: 0, note: 'Za kadrem'});
      case 'ExposureSettings':
      case 'PhotoReveal': return replace({...base, shot: 0});
      case 'BeforeAfter': return replace({...base, before: 0, after: 1});
      case 'ContactSheet': return replace({...base, shots: [0, 1]});
      default: replace(base);
    }
  }
  async function loadMovie() {
    setStatus('Przygotowuję film…');
    try {
      setMovie((await options.background()).url);
      setStatus('');
    } catch { setStatus('Film niedostępny. Ponów próbę.'); }
  }
  return <>
    <header>
      <strong>Otwarcia · 30 kl./s</strong>
      {!movie && <button type="button" onClick={loadMovie} disabled={status === 'Przygotowuję film…'}>
        Wczytaj film w tle</button>}
      <span role="status">{status}</span>
    </header>
    <section className="openingGrid">
      {items.map((item, i) => <Tile key={i} index={i} selected={i === index} choose={() => select(i)}
        design={item} frame={frame} movie={movie} preview={options.preview} save={options.save}/>)}
    </section>
    <label>Klatka {frame} / {frames - 1} · {(frame / 30).toFixed(2)} s
      <input type="range" min={0} max={frames - 1} value={frame} aria-label="Wspólna klatka"
        onChange={e => scrub(e.target.valueAsNumber)}/>
    </label>
    <header><strong>Edytujesz {'ABC'[index]}</strong>
      <button type="button" disabled={items.length === 3}
        onClick={() => {setItems([...items, {...design}]); select(items.length);}}>Dodaj kopię</button>
      <button type="button" disabled={items.length === 1}
        onClick={() => {setItems(items.filter((_, i) => i !== index)); select(0);}}>Usuń wariant</button>
    </header>
    <section className="openingFields">
      <label>Szablon<select value={composition} onChange={e => change(e.target.value as Design['composition'])}>
        {Object.entries(names).map(([key, name]) => <option key={key} value={key}>{name}</option>)}
      </select></label>
      {(['location', 'note', 'route'] as const).map(key => design[key] !== undefined &&
        <label key={key}>{({location: 'Tytuł', note: 'Notatka', route: 'Trasa z atlasu'})[key]}
          <input value={design[key]} maxLength={key === 'note' ? 120 : key === 'route' ? 32 : 80}
            onChange={e => update({[key]: e.target.value})}/></label>)}
      {composition === 'LocationIntro' && <label>Krój tytułu
        <select value={design.serif ? 'serif' : 'sans'} onChange={e => update({serif: e.target.value === 'serif'})}>
          <option value="sans">Prosty</option><option value="serif">Szeryfowy</option>
        </select></label>}
      {(['shot', 'before', 'after'] as const).map(key => design[key] !== undefined &&
        <label key={key}>{({shot: 'Ujęcie JPEG', before: 'Przed', after: 'Po'})[key]}
          <select value={design[key]} onChange={e => update({[key]: Number(e.target.value)})}>
            {Array.from({length: options.shots}, (_, i) => <option key={i} value={i}>{i + 1}</option>)}
          </select></label>)}
      {design.shots && <label>Ujęcia JPEG (2–6)
        <select multiple value={design.shots.map(String)}
          onChange={e => update({shots: Array.from(e.target.selectedOptions, o => Number(o.value))})}>
          {Array.from({length: options.shots}, (_, i) => <option key={i} value={i}>{i + 1}</option>)}
        </select></label>}
      <label>Akcent<select value={color} onChange={e => update({color: e.target.value as Design['color']})}>
        <option value="amber">Złoty</option><option value="white">Biały</option>
      </select></label>
      {(['start', 'end'] as const).map(key => <label key={key}>
        {key === 'start' ? 'Pierwsza klatka' : 'Koniec (bez tej klatki)'}
        <input type="number" min={key === 'start' ? 0 : start + 1}
          max={key === 'start' ? frames - 1 : Math.min(frames, start + 300)}
          value={Number.isNaN(design[key]) ? '' : design[key]}
          onChange={e => update({[key]: e.target.valueAsNumber})}/>
      </label>)}
    </section>
    <small>Do 300 klatek. Zapisujesz tylko wybrany wariant jako nową wersję.</small>
  </>;
}

export function mount(host: HTMLElement, options: Options) {
  const root = createRoot(host);
  let live = true;
  options.preview({composition: 'Progress', color: 'white', start: 0, end: 1})
    .then(data => {
      if (live) root.render(<Compare options={options} frames={data.frames}/>);
    }).catch(error => { if (live) root.render(errorText(error)); });
  return () => { live = false; root.unmount(); };
}
