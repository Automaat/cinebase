import React, {useLayoutEffect, useRef} from 'react';
import type {Request} from './request.ts';

const ink = '#101b26';
const paper = '#fffaf0';
const fill: React.CSSProperties = {position: 'absolute', inset: 0};
const centered: React.CSSProperties = {display: 'grid', placeItems: 'center'};
const display = '"Avenir Next", "DejaVu Sans", Arial, sans-serif';
const mono = '"SFMono-Regular", "DejaVu Sans Mono", monospace';

function Type({children, size, height}: {children: React.ReactNode; size: number; height: number}) {
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const node = box.current!;
    // Measure the actual fallback face, including unbroken words and Polish accents.
    let low = 1, high = size;
    while (low < high) {
      const mid = Math.ceil((low + high) / 2);
      node.style.fontSize = mid + 'px';
      if (node.scrollHeight > height || node.scrollWidth > node.clientWidth) high = mid - 1;
      else low = mid;
    }
    node.style.fontSize = low + 'px';
  });
  return <div style={{...centered, gridTemplateColumns: '100%', height, width: '100%'}}>
    <div ref={box} lang="pl" style={{width: '100%', fontSize: size, lineHeight: 1.18,
      fontWeight: 700, textAlign: 'center', overflowWrap: 'anywhere'}}>{children}</div>
  </div>;
}

export function Overlay({request: r, frame, Picture = 'img'}: {
  request: Request; frame: number;
  Picture?: React.ElementType<{src: string; style: React.CSSProperties}>;
}) {
  if (frame < 0 || frame >= r.frames) return null;
  const print = (src: string, style?: React.CSSProperties) =>
    <Picture src={src} style={{width: '100%', height: '100%', objectFit: 'contain', ...style}} />;
  const accent = r.color === 'amber' ? '#ffb52e' : '#ffffff';
  const progress = (frame + 1) / r.frames;
  if (r.composition === 'Progress') return <div style={{
    position: 'absolute', top: '8%', left: '10%', height: '1.5%',
    width: 80 * progress + '%', minWidth: '0.5%', backgroundColor: accent,
  }} />;
  const portrait = r.height > r.width;
  const scale = Math.min(r.width, r.height) / 720;
  const enter = 1 - (1 - (Math.min(frame + 1, 12) / Math.min(r.frames, 12))) ** 3;
  const panel: React.CSSProperties = {
    background: 'rgba(10,21,32,0.94)', padding: 22, boxSizing: 'border-box',
    width: '94%', color: paper, borderTop: '4px solid ' + accent,
    transform: 'translateY(' + 22 * (1 - enter) + 'px)',
  };
  const tag = (text: string) => <div style={{font: 'bold 17px ' + mono,
    letterSpacing: 3, textAlign: 'center', color: accent}}>{text}</div>;

  function scene() {
    switch (r.composition) {
      case 'PhotoReveal':
        return <div style={{...fill, background: paper, padding: 13,
          clipPath: 'inset(0 0 ' + (1 - enter) * 100 + '% 0)'}}>
          {print(r.photo, {transform: 'scale(' + (0.95 + 0.05 * progress) + ')'})}
        </div>;
      case 'BehindTheShot':
        return <div style={{...panel, display: 'flex', flexDirection: portrait ? 'column' : 'row',
          gap: 20, alignItems: 'center'}}>
          {print(r.photo, {width: portrait ? '100%' : '48%', height: portrait ? 440 : 300})}
          <div style={{width: '100%', minWidth: 0}}>
            {tag('ZA KADREM')}<Type size={36} height={180}>{r.note}</Type>
          </div>
        </div>;
      case 'ExposureSettings':
        return <div style={{...panel, alignSelf: 'end'}}>
          {tag('EKSPOZYCJA')}
          <Type size={36} height={108}>{r.settings ?? 'Brak danych EXIF'}</Type>
        </div>;
      case 'TravelRoute':
        return <div style={panel}>
          <svg viewBox="0 0 1000 500" width="100%" style={{display: 'block', maxHeight: 280}}>
            <polyline points={r.path.join(' ')} stroke={paper} opacity={0.28} strokeWidth={4} fill="none" />
            <polyline points={r.path.join(' ')} stroke={accent} strokeWidth={10} fill="none"
              strokeLinecap="round" strokeLinejoin="round" pathLength={1}
              strokeDasharray="1" strokeDashoffset={1 - progress} />
            {[r.path[0], r.path.at(-1)!].map(([x, y], i) =>
              <circle key={i} cx={x} cy={y} r={13} fill={ink} stroke={accent} strokeWidth={6} />)}
          </svg>
          <Type size={42} height={78}>{r.route}</Type>
        </div>;
      case 'ContactSheet': {
        const columns = portrait || r.photos.length === 2 ? 2 : 3;
        const rows = Math.ceil(r.photos.length / columns);
        return <div style={{...fill, background: ink, display: 'grid', padding: 14, gap: 12,
          gridTemplateColumns: 'repeat(' + columns + ', minmax(0, 1fr))',
          gridTemplateRows: 'repeat(' + rows + ', minmax(0, 1fr))'}}>
          {r.photos.map((src, i) => <div key={i} style={{position: 'relative', opacity:
            Math.min(1, Math.max(0, progress * r.photos.length - i))}}>
            {print(src, {...fill, objectFit: 'cover'})}
            <span style={{position: 'absolute', left: 0, bottom: 0, background: accent, color: ink,
              padding: '4px 9px', font: 'bold 16px ' + mono}}>0{i + 1}</span>
          </div>)}
        </div>;
      }
      case 'KineticCaptions': {
        const cue = r.cues.find(c => c.start <= frame && frame < c.end);
        if (!cue) return null;
        const words = cue.text.trim().split(/\s+/);
        const active = Math.floor(words.length * (frame - cue.start) / (cue.end - cue.start));
        return <div style={{...panel, alignSelf: 'end'}}>
          <Type size={50} height={220}>{words.map((word, i) => <React.Fragment key={i}>
            {i > 0 && ' '}<span style={i === active ? {color: ink, backgroundColor: accent} : {}}>{word}</span>
          </React.Fragment>)}</Type>
        </div>;
      }
      case 'BeforeAfter': {
        const split = r.frames === 1 ? 50 : 100 * frame / (r.frames - 1);
        return <div style={{...fill, background: ink, overflow: 'hidden'}}>
          {print(r.before, {...fill, objectFit: 'cover'})}
          {print(r.after, {...fill, objectFit: 'cover', clipPath: 'inset(0 ' + (100 - split) + '% 0 0)'})}
          <div style={{position: 'absolute', top: 0, bottom: 0, width: 4, backgroundColor: accent,
            left: split + '%'}} />
          <div style={{position: 'absolute', bottom: 18, left: 18, background: ink, padding: '8px 12px'}}>
            {tag(split === 0 ? 'PRZED' : split === 100 ? 'PO' : 'PO / PRZED')}
          </div>
        </div>;
      }
      case 'LocationIntro':
        return <div style={{...panel, fontFamily: r.serif ? 'Georgia, serif' : display}}>
          <svg width="100%" height="54" viewBox="0 0 48 54">
            <path d="M24 52Q4 30 4 22a20 20 0 1 1 40 0Q44 30 24 52" fill={accent} />
            <circle cx="24" cy="21" r="8" fill={ink} />
          </svg>
          <Type size={64} height={198}>{r.location}</Type>
        </div>;
    }
  }

  return <div style={{position: 'absolute', width: r.width / scale, height: r.height / scale,
    transformOrigin: 'top left', transform: 'scale(' + scale + ')', fontFamily: display}}>
    <div style={{...centered, position: 'absolute', inset: portrait ? '14% 14% 22% 10%' : '12% 10% 12%',
      gridTemplateColumns: '100%', gridTemplateRows: '100%', overflow: 'hidden'}}>{scene()}</div>
  </div>;
}
