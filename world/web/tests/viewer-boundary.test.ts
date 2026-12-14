import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import ts from 'typescript';

const src = fileURLToPath(new URL('../src/', import.meta.url));

/** Modules World's own code loads at runtime from an entry, static or lazy. Type-only imports are erased. */
function reachable(entry: string) {
  const seen = new Set<string>();
  const resolveSpec = (from: string, spec: string) => {
    if (!spec.startsWith('.')) return;
    const base = resolve(dirname(from), spec.replace(/\.js$/, ''));
    return [base, base + '.ts', base + '.tsx', base + '/index.ts', base + '/index.tsx']
      .find(file => /\.tsx?$/.test(file) && existsSync(file));
  };
  const walk = (file: string) => {
    if (seen.has(file)) return;
    seen.add(file);
    const source = ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
    const visit = (node: ts.Node) => {
      let spec: string | undefined;
      if (ts.isImportDeclaration(node) && !node.importClause?.isTypeOnly && ts.isStringLiteral(node.moduleSpecifier)) {
        spec = node.moduleSpecifier.text;
      } else if (ts.isExportDeclaration(node) && !node.isTypeOnly && node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)) {
        spec = node.moduleSpecifier.text;
      } else if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword
        && node.arguments[0] && ts.isStringLiteral(node.arguments[0])) {
        spec = node.arguments[0].text;
      }
      const next = spec && resolveSpec(file, spec);
      if (next) walk(next);
      ts.forEachChild(node, visit);
    };
    visit(source);
  };
  walk(resolve(src, entry));
  return new Set([...seen].map(file => relative(src, file)));
}

const STANDALONE_ONLY = ['hud/ScopeAddRepoView.tsx', 'hud/ScopeEditView.tsx', 'desktop-host.ts'];
const KNOWN_VIEWER_LEAKS: string[] = [];

test('standalone-only modules exist and the standalone app still loads them', () => {
  const standalone = reachable('main.ts');
  for (const file of STANDALONE_ONLY) {
    assert.ok(existsSync(resolve(src, file)), `${file} was renamed or removed. Update this list.`);
    assert.ok(standalone.has(file), `${file} is no longer used by the standalone app`);
  }
});

test('the hosted viewer loads no new standalone-only module, and the leak list only shrinks', () => {
  const viewer = reachable('embed.ts');
  const leaks = STANDALONE_ONLY.filter(file => viewer.has(file));
  const added = leaks.filter(file => !KNOWN_VIEWER_LEAKS.includes(file));
  const fixed = KNOWN_VIEWER_LEAKS.filter(file => !viewer.has(file));
  assert.deepEqual(added, [], 'the hosted viewer must not load standalone-only code');
  assert.deepEqual(fixed, [], 'these left the hosted viewer. Remove them from KNOWN_VIEWER_LEAKS');
});

test('the host SDK that Cloud bundles loads nothing outside src/host', () => {
  const outside = [...reachable('host/index.ts')].filter(file => !file.startsWith('host/'));
  assert.deepEqual(outside, []);
});
