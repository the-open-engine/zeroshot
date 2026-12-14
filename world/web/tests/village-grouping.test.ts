import assert from 'node:assert/strict';
import test from 'node:test';
import { baseName, buildingPath, folderRelativeFile, folders, topFolder } from '../src/village-grouping';

// Boundary cases shared by inspectors, work placement, markers and collision anchors.
test('folders distinguish ancestors, similarly named siblings and root files', () => {
  assert.equal(folders.contains('src/a', 'src/a/file.ts'), true);
  assert.equal(folders.contains('src/a', 'src/ab/file.ts'), false);
  assert.equal(folders.contains('src/a', 'src/a'), true);
  assert.equal(folders.contains('', 'README.md'), true);
  assert.equal(folders.parentOf('README.md'), '');
  assert.equal(folders.parentOf('src/a/file.ts'), 'src/a');
  assert.deepEqual(folders.partsAt('src/a/file.ts'), ['src', 'src/a', 'src/a/file.ts']);
  assert.deepEqual(folders.partsAt(''), []);
  assert.equal(folders.topGroup('src/a/file.ts'), 'src');
  assert.equal(folders.topGroup('README.md'), 'README.md');
  assert.equal(baseName('src/a/file.ts'), 'file.ts');
  assert.equal(baseName('src/'), '', 'display callers retain their own fallback');
});

test('visible holders preserve identity, first ties and fallback to the town square', () => {
  const square = { path: '' }, district = { path: 'src' }, building = { path: 'src/a' };
  const duplicate = { path: 'src/a' }, file = { path: 'src/a/file.ts' };
  const all = [square, district, building, duplicate, file];
  const resolve = (path: string) => folders.deepestHolder(path, all, item => item.path);
  assert.equal(resolve('src/a/file.ts'), file);
  assert.equal(resolve('src/a/other.ts'), building);
  assert.equal(resolve('src/ab/file.ts'), district);
  assert.equal(resolve('README.md'), square);
  assert.equal(folders.deepestHolder('README.md', [district], item => item.path), undefined);
  assert.equal(folders.deepestHolder('src/a/f.ts', all, item => item.path || undefined), building);
  // Collision paths can be in different branches. Keep the existing longest-key preference.
  const wide = { path: 'long-folder' };
  assert.equal(folders.deepestHolder(['src/a/other.ts', 'long-folder/f.ts'], [...all, wide], item => item.path), wide);
});

test('replay work and changed-file lists retain their existing grouping levels', () => {
  assert.equal(topFolder('README.md'), undefined);
  assert.equal(topFolder('src/file.ts'), 'src');
  assert.equal(topFolder('/outside/file.ts'), undefined, 'absolute legacy observations have no top folder');
  assert.equal(buildingPath('README.md'), '');
  assert.equal(buildingPath('src/file.ts'), 'src');
  assert.equal(buildingPath('src/a/deep/file.ts'), 'src/a');
  assert.equal(folderRelativeFile('.', 'README.md'), 'README.md');
  assert.equal(folderRelativeFile('.', 'src/file.ts'), undefined);
  assert.equal(folderRelativeFile('src/a', 'src/a/deep/file.ts'), 'deep/file.ts');
  assert.equal(folderRelativeFile('src/a', 'src/ab/file.ts'), undefined);
  assert.equal(folderRelativeFile('src/a', 'src/a'), undefined);
});

// One cross-folder outlier hid every folder name, and a second block from the same folder only got `(2)`.
