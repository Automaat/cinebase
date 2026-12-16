import {writeFile} from 'node:fs/promises';
import {ensureBrowser} from '@remotion/renderer';

const browser = await ensureBrowser();
if (browser.type !== 'local-puppeteer-browser') throw new Error('No local browser');
await writeFile('node_modules/.browser-path', browser.path);
