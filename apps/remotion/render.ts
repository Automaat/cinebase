import {readFileSync} from 'node:fs';
import {mkdir, mkdtemp, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {bundle} from '@remotion/bundler';
import {makeCancelSignal, renderMedia, selectComposition} from '@remotion/renderer';
import {parse} from './request.ts';

async function render() {
  const inputProps = parse(JSON.parse(readFileSync(0, 'utf8')));
  const browserExecutable = await readFile('node_modules/.browser-path', 'utf8');
  if (!browserExecutable) throw new Error('No local browser');
  const dir = await mkdtemp(join(tmpdir(), 'cinebase-'));
  const {cancel, cancelSignal} = makeCancelSignal();
  const timer = setTimeout(cancel, 300_000);
  try {
    await mkdir(join(dir, 'empty'));
    const serveUrl = await bundle({
      entryPoint: join(import.meta.dirname, 'composition.tsx'),
      outDir: join(dir, 'bundle'),
      publicDir: join(dir, 'empty'),
      enableCaching: false,
      gitSource: null,
    });
    const options = {
      serveUrl, inputProps, browserExecutable, cancelSignal,
      timeoutInMilliseconds: 30_000,
    };
    const composition = await selectComposition({...options, id: 'Overlay'});
    await renderMedia({
      ...options, composition, outputLocation: process.argv[2], overwrite: false,
      codec: 'prores', proResProfile: '4444', pixelFormat: 'yuva444p10le',
      imageFormat: 'png', muted: true, concurrency: 1, offthreadVideoThreads: 1,
      frameRange: [0, inputProps.frames - 1], licenseKey: null,
    });
  } finally {
    clearTimeout(timer);
    await rm(dir, {recursive: true, force: true});
  }
}

await render();
