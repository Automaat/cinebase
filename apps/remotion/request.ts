export type Design = {composition: 'Progress'; color: 'amber' | 'white'};
export type Request = Design & {
  width: number;
  height: number;
  fps: 30;
  frames: number;
};

export function parse(value: unknown): Request {
  if (!value || typeof value !== 'object') throw new Error('Missing request');
  const data = value as Record<string, unknown>;
  const {composition, color, width, height, fps, frames} = data;
  if (
    Object.keys(data).length !== 6 ||
    composition !== 'Progress' ||
    (color !== 'amber' && color !== 'white') ||
    typeof width !== 'number' || typeof height !== 'number' ||
    ![[720, 1280], [1080, 1920], [2160, 3840]].some(
      ([w, h]) => (w === width && h === height) || (w === height && h === width),
    ) ||
    fps !== 30 || typeof frames !== 'number' ||
    !Number.isInteger(frames) || frames < 1 || frames > 300
  ) throw new Error('Invalid overlay request');
  return {composition, color, width, height, fps, frames};
}
