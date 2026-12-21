'use strict';

const assert = require('node:assert/strict');
const childProcess = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { describe, it } = require('node:test');

const distribution = require('../../scripts/distribution');
const installer = require('../../npm/zeroshot/lib/install');
const packageManifest = require('../../npm/zeroshot/package.json');

const packageSource = path.resolve(__dirname, '..', '..', 'npm', 'zeroshot');

function stageLauncherWithNative(t, nativeScript) {
  const packageRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'zeroshot-npm-shim-'));
  t.after(() => fs.rmSync(packageRoot, { recursive: true, force: true }));
  for (const entry of ['bin/zeroshot.js', 'lib', 'targets.json']) {
    fs.cpSync(path.join(packageSource, entry), path.join(packageRoot, entry), {
      recursive: true,
    });
  }
  const native = path.join(packageRoot, 'bin', 'native', installer.selectTarget().executable);
  fs.mkdirSync(path.dirname(native));
  fs.writeFileSync(native, `#!/bin/sh\n${nativeScript}\n`, { mode: 0o755 });
  return { launcher: path.join(packageRoot, 'bin', 'zeroshot.js'), native };
}

describe('npm binary shim', () => {
  // Node ignores SIGPIPE and SIGXFSZ, so re-raising them cannot end the launcher; it must then exit
  // with the status a shell reports for that signal death. Other signals still end it the same way.
  for (const [signal, forwarded] of [
    ['SIGPIPE', false],
    ['SIGXFSZ', false],
    ['SIGTERM', true],
  ]) {
    it(
      `reports a native process killed by ${signal} as a failure`,
      { skip: process.platform === 'win32' && 'POSIX signals only' },
      (t) => {
        const { launcher, native } = stageLauncherWithNative(
          t,
          `ulimit -c 0\nkill -s ${signal.slice(3)} $$`
        );
        assert.equal(childProcess.spawnSync(native).signal, signal);

        const result = childProcess.spawnSync(process.execPath, [launcher], { encoding: 'utf8' });
        assert.equal(result.error, undefined);
        assert.equal(result.stderr, '');
        assert.deepEqual(
          { status: result.status, signal: result.signal },
          forwarded
            ? { status: null, signal }
            : { status: 128 + os.constants.signals[signal], signal: null }
        );
      }
    );
  }

  it('owns the canonical public package and command', () => {
    assert.equal(packageManifest.name, '@the-open-engine-company/zeroshot');
    assert.equal(packageManifest.homepage, 'https://zeroshot.sh');
    assert.deepEqual(packageManifest.bin, { zeroshot: 'bin/zeroshot.js' });
    assert.equal(packageManifest.scripts.postinstall, 'node install.js');
    assert.equal(packageManifest.files.includes('skills/'), true);
  });

  it('downloads from canonical GitHub v-tags', () => {
    assert.equal(installer.RELEASE_TAG_PREFIX, 'v');
    assert.equal(
      installer.archiveName('8.0.0', 'aarch64-apple-darwin'),
      'zeroshot-v8.0.0-aarch64-apple-darwin.tar.gz'
    );
  });

  for (const [platform, status, version, canDownload] of [
    ['win32', null, null, false],
    ['win32', 1, '2.56.1.windows.1', false],
    ['win32', 0, '2.56.0.windows.1', false],
    ['win32', 0, '2.56.1.windows.1', true],
    ['win32', 0, '2.100.0.windows.1', true],
    ['linux', null, null, true],
  ]) {
    it(`checks the Git prerequisite on ${platform} with version ${version} and exit ${status}`, async (t) => {
      t.mock.property(process, 'platform', platform);
      const git = t.mock.method(childProcess, 'spawnSync', () => ({
        status,
        stdout: version && `git version ${version}\n`,
      }));
      const fetchBuffer = t.mock.fn(() => {
        throw new Error('download started');
      });
      await assert.rejects(
        installer.install({ packageMetadata: { version: '8.0.0' }, arch: 'x64', fetchBuffer }),
        canDownload ? /download started/ : /Install Git for Windows 2\.56\.1 or newer/
      );
      assert.equal(fetchBuffer.mock.callCount(), canDownload ? 1 : 0);
      assert.equal(git.mock.callCount(), platform === 'win32' ? 1 : 0);
    });
  }

  it('matches the authoritative target manifest', () => {
    for (const target of distribution.targets) {
      assert.deepEqual(installer.selectTarget(target.platform, target.arch), {
        target: target.target,
        executable: target.executable,
        resticExecutable: target.resticExecutable,
      });
    }
    assert.throws(() => installer.selectTarget('plan9', 'mips'), /UNSUPPORTED_ZEROSHOT_HOST/);
  });

  it('verifies archive checksums before extraction', () => {
    const archive = distribution.createArchive([
      { name: 'zeroshot', contents: Buffer.from('binary') },
      { name: 'restic', contents: Buffer.from('restic') },
    ]);
    const filename = installer.archiveName('8.0.0', 'x86_64-unknown-linux-musl');
    const manifest = `${distribution.sha256(archive)}  ${filename}\n`;
    assert.doesNotThrow(() => installer.verifyArchive(filename, archive, manifest));
    assert.throws(
      () => installer.verifyArchive(filename, Buffer.from('tampered'), manifest),
      /CHECKSUM_MISMATCH/
    );
  });
});
