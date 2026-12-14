import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const revision = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
const stage = mkdtempSync(join(tmpdir(), 'world-embed-'));
try {
  const output = join(root, 'dist');
  mkdirSync(join(stage, 'viewer'));
  for (const name of ['embed.html', 'assets', 'ui']) {
    cpSync(join(output, name), join(stage, 'viewer', name), {
      recursive: true,
      filter: (src) => !/\/(?:standalone|phone-qr)-[^/]+\.js$/.test(src),
    });
  }
  cpSync(join(output, 'sdk'), join(stage, 'sdk'), { recursive: true });
  const pkg = {
    name: '@zeroshot/world-embed', version: '0.0.0-' + revision, private: true, type: 'module',
    main: './sdk/host/index.js', types: './sdk/host/index.d.ts', revision,
    repository: 'https://github.com/the-open-engine/zeroshot-world',
  };
  writeFileSync(join(stage, 'package.json'), JSON.stringify(pkg, null, 2) + '\n');
  execFileSync('npm', ['pack', '--ignore-scripts', '--silent', '--pack-destination', output],
    { cwd: stage, stdio: 'inherit' });
} finally {
  rmSync(stage, { recursive: true, force: true });
}
