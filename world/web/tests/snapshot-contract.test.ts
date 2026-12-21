import assert from 'node:assert/strict';
import test from 'node:test';
import { readSnapshot } from '../src/snapshot-contract';

test('complete and loading snapshots require the v1 schema version', () => {
  for (const envelope of [{ factories: [] }, { loading: true }]) {
    assert.equal(readSnapshot({ ...envelope, schemaVersion: 1 }).schemaVersion, 1);
    assert.throws(() => readSnapshot(envelope), /snapshot version/);
    for (const schemaVersion of [null, 0, 2, '1', true]) {
      assert.throws(() => readSnapshot({ ...envelope, schemaVersion }), /snapshot version/);
    }
  }
});
