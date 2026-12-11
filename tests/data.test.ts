import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { displayCell, nextPageOffset } from '../src/data.ts';

test('distinguishes null, empty text, and nested values', () => {
  assert.equal(displayCell(null), 'NULL');
  assert.equal(displayCell(''), '');
  assert.equal(displayCell({ region: 'EU' }), '{"region":"EU"}');
});

test('paginates without accidentally skipping a partial page', () => {
  assert.equal(nextPageOffset(100, 25), 125);
});
