export type Cue = {start: number; end: number; text: string};
type Point = [number, number];
type Template =
  | {composition: 'Progress'}
  | {composition: 'PhotoReveal'; photo: string}
  | {composition: 'BehindTheShot'; photo: string; note: string}
  | {composition: 'ExposureSettings'; settings: string | null}
  | {composition: 'TravelRoute'; path: Point[]; route: string}
  | {composition: 'ContactSheet'; photos: string[]}
  | {composition: 'KineticCaptions'; cues: Cue[]}
  | {composition: 'BeforeAfter'; before: string; after: string}
  | {composition: 'LocationIntro'; location: string; serif?: boolean};

export type Request = Template & {
  color: 'amber' | 'white';
  width: number;
  height: number;
  fps: 30;
  frames: number;
};

function check(ok: unknown): asserts ok {
  if (!ok) throw new Error('Invalid overlay request');
}

function object(value: unknown): asserts value is Record<string, unknown> {
  check(value && typeof value === 'object' && !Array.isArray(value));
}

function label(value: unknown, limit: number) {
  check(typeof value === 'string' && value.trim() && [...value].length <= limit &&
    !/[\u0000-\u001f\u007f-\u009f]/.test(value));
}

function jpeg(value: unknown) {
  check(typeof value === 'string' && value.length < 24_000_000 &&
    /^data:image\/jpeg;base64,\/9j\/[a-zA-Z0-9+/]+=*$/.test(value));
}

function integer(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value);
}

export function parse(value: unknown): Request {
  object(value);
  const {composition, color, width, height, fps, frames, ...fields} = value;
  check((color === 'amber' || color === 'white') &&
    [[720, 1280], [1080, 1920], [2160, 3840]].some(
      ([w, h]) => (w === width && h === height) || (w === height && h === width),
    ) && fps === 30 && integer(frames) && frames >= 1 && frames <= 300);
  const count = (n: number) => check(Object.keys(fields).length === n);
  switch (composition) {
    case 'Progress':
      count(0);
      break;
    case 'PhotoReveal':
      count(1);
      jpeg(fields.photo);
      break;
    case 'BehindTheShot':
      count(2);
      jpeg(fields.photo);
      label(fields.note, 120);
      break;
    case 'ExposureSettings':
      count(1);
      if (fields.settings !== null) label(fields.settings, 128);
      break;
    case 'TravelRoute':
      count(2);
      label(fields.route, 32);
      check(Array.isArray(fields.path) && fields.path.length >= 2 && fields.path.length <= 512);
      for (const point of fields.path) {
        check(Array.isArray(point) && point.length === 2 &&
          point.every(Number.isFinite) && point[0] >= 0 && point[0] <= 1000 &&
          point[1] >= 0 && point[1] <= 500);
      }
      break;
    case 'ContactSheet':
      count(1);
      check(Array.isArray(fields.photos) && fields.photos.length >= 2 && fields.photos.length <= 6);
      fields.photos.forEach(jpeg);
      break;
    case 'KineticCaptions': {
      count(1);
      check(Array.isArray(fields.cues) && fields.cues.length > 0);
      let last = 0;
      for (const cue of fields.cues) {
        object(cue);
        const {start, end, text} = cue;
        check(Object.keys(cue).length === 3 && integer(start) && integer(end) &&
          last <= start && start < end && end <= frames);
        label(text, 512);
        last = end;
      }
      break;
    }
    case 'BeforeAfter':
      count(2);
      jpeg(fields.before);
      jpeg(fields.after);
      break;
    case 'LocationIntro':
      count('serif' in fields ? 2 : 1);
      check(!('serif' in fields) || typeof fields.serif === 'boolean');
      label(fields.location, 80);
      break;
    default:
      throw new Error('Unknown overlay');
  }
  return value as Request;
}
