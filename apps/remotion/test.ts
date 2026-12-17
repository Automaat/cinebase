import assert from 'node:assert/strict';
import test from 'node:test';
import {parse} from './request.ts';

const valid = {composition: 'Progress', color: 'white', width: 3840, height: 2160, fps: 30, frames: 300};

test('accepts only bounded local compositions', () => {
  assert.deepEqual(parse(valid), valid);
  for (const change of [
    {composition: '../other'}, {src: 'https://example.invalid'}, {color: 'url(file:///x)'},
    {width: 2160}, {height: 1280}, {fps: 60}, {frames: 0}, {frames: 301}, {frames: 1.5},
  ]) assert.throws(() => parse({...valid, ...change}));
});

test('limits each template to its resolved inputs', () => {
  const photo = 'data:image/jpeg;base64,/9j/2Q==';
  for (const design of [
    {composition: 'PhotoReveal', photo},
    {composition: 'LocationIntro', location: 'Łódź', serif: true},
    {composition: 'BehindTheShot', photo, note: 'Światło '.repeat(15)},
    {composition: 'ExposureSettings', settings: null},
    {composition: 'ExposureSettings', settings: 'f/2.8 · 1/250 s · ISO 400'},
    {composition: 'TravelRoute', route: 'Łuk', path: [[0, 0], [1000, 500]]},
    {composition: 'ContactSheet', photos: [photo, photo]},
    {composition: 'KineticCaptions', cues: [{start: 12, end: 300, text: 'W cieniu'}]},
    {composition: 'BeforeAfter', before: photo, after: photo},
    {composition: 'LocationIntro', location: 'Ł'.repeat(80)},
  ]) {
    const input = {...valid, ...design};
    assert.deepEqual(parse(input), input);
    assert.throws(() => parse({...input, src: 'file:///private/shot.jpg'}));
  }
  for (const invalid of [
    {composition: 'PhotoReveal', photo: 'file:///capture.ARW'},
    {composition: 'BehindTheShot', photo, note: 'A'.repeat(121)},
    {composition: 'ExposureSettings', settings: ''},
    {composition: 'TravelRoute', route: 'Łuk', path: [[0, 0], [1000, 501]]},
    {composition: 'ContactSheet', photos: [photo, 'https://example.invalid']},
    {composition: 'KineticCaptions', cues: [{start: 0, end: 301, text: 'late'}]},
    {composition: 'KineticCaptions', cues: [
      {start: 0, end: 3, text: 'a'}, {start: 2, end: 4, text: 'b'},
    ]},
    {composition: 'BeforeAfter', before: photo, after: 'data:image/png;base64,abc'},
    {composition: 'LocationIntro', location: '   '},
  ]) assert.throws(() => parse({...valid, ...invalid}));
});
