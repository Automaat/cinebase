import {writeFile} from 'node:fs/promises';
import {ensureBrowser} from '@remotion/renderer';
import {build} from 'esbuild';

await build({
  entryPoints: ['openings.tsx'], outfile: 'node_modules/.openings.js',
  bundle: true, minify: true, format: 'esm', legalComments: 'eof',
});

const browser = await ensureBrowser();
if (browser.type !== 'local-puppeteer-browser') throw new Error('No local browser');
await writeFile('node_modules/.browser-path', browser.path);
