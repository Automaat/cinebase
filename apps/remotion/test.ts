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
