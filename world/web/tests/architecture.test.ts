import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import ts from 'typescript';

const pure = [
  'embed-options', 'snapshot-state', 'world-positions', 'world-audit', 'village-grouping',
  'capture-labels', 'snapshot-composite', 'repository-bindings', 'snapshot-contract', 'host-link', 'recent-work', 'agent-path', 'walk-track', 'agent-motion', 'crew-motion', 'drone-motion', 'village-agents', 'zeroshot-stages',
  'branch-status', 'branch-labels', 'layers/collisions/model', 'layers/pipeline/types', 'layers/pipeline/model', 'layers/pipeline/events', 'layers/pipeline/couriers', 'min-heap', 'village-tree', 'village-interior', 'village-model', 'constants', 'math', 'time', 'format', 'projection-index', 'projection', 'selectors', 'timeline-state',
  'archetypes', 'hit-testing', 'tooltip-content', 'tooltip-position', 'iso-primitives', 'iso-facades', 'ground-route', 'street-network', 'street-branches', 'regional-trunks', 'layout/roads', 'road-relations', 'town-placement', 'layout/compound', 'layout/static', 'layout/compound-build', 'layout/world', 'settlement-clearing', 'terrain-noise', 'world-coast', 'camera', 'canvas-gestures', 'export-plan', 'activity-model', 'director', 'film-dissolve', 'cameraman', 'clip-feedback', 'ward-zoom',
];
const read = (file: string) => readFileSync(new URL(file, import.meta.url), 'utf8');

test('foundation and layout modules stay independent of browsers and the network', () => {
  for (const name of pure) {
    const code = read(`../src/${name}.ts`).replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/[^\n]*/g, '');
    assert.doesNotMatch(code, /\b(?:document|window|localStorage|matchMedia)\b|\b(?:fetch|alert)\s*\(/, name);
  }
});

// A layer or feature type reached from the core world types puts their 170+ importers back into one type cycle.
test('core world types never import back into layers or their own importers', () => {
  const options = { module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler };
  const isCore = (file: string) => /\/src\/world-(?:[a-z-]+-)?types\.ts$/.test(file);
  const queue = [fileURLToPath(new URL('../src/world-types.ts', import.meta.url))], seen = new Set(queue);
  for (const file of queue) {
    const visit = (node: ts.Node): void => {
      const spec = (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) ? node.moduleSpecifier
        : ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument) ? node.argument.literal
          : ts.isModuleDeclaration(node) ? node.name : undefined;
      const target = spec && ts.isStringLiteral(spec) ? ts.resolveModuleName(spec.text, file, options, ts.sys).resolvedModule : undefined;
      const to = target && !target.isExternalLibraryImport ? target.resolvedFileName : undefined;
      if (to) assert.ok(!to.includes('/src/layers/') && (isCore(file) || !isCore(to)), `${file} -> ${to}`);
      if (to && !seen.has(to)) { seen.add(to); queue.push(to); }
      node.forEachChild(visit);
    };
    visit(ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true));
  }
});

test('both entry points use the same complete shell and require external scripts', () => {
  const standalone = read('../index.html');
  const embed = read('../embed.html');
  for (const html of [standalone, embed]) {
    const shell = html === standalone ? html.replace('<script type="application/json" id="world-bootstrap"></script>', '') : html;
    const scripts = [...shell.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)];
    assert.equal(scripts.length, 1);
    assert.match(scripts[0][1], /type="module"/);
    assert.match(scripts[0][1], html === standalone ? /src="\.\/src\/main\.ts"/ : /src="\.\/src\/embed\.ts"/);
    assert.equal(scripts[0][2].trim(), '');
    assert.match(html, /script-src 'self'/);
    assert.doesNotMatch(html, /unsafe-eval|unsafe-inline|<style\b|\son\w+=/i);
  }
  const markup = (html: string) => html.split('<body>')[1].split('<script')[0];
  assert.equal(markup(standalone), markup(embed));
  for (const id of ['scene', 'minimap', 'labels', 'hud-bar', 'hud-root']) {
    assert.ok(markup(embed).includes(`id="${id}"`), id);
  }
});

test('web sources never call blocking browser modal dialogs', () => {
  const srcRoot = fileURLToPath(new URL('../src', import.meta.url));
  const walk = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap(entry =>
      entry.isDirectory() ? walk(join(dir, entry.name)) : /\.(ts|tsx)$/.test(entry.name) ? [join(dir, entry.name)] : [],
    );
  for (const file of walk(srcRoot)) {
    const code = readFileSync(file, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/[^\n]*/g, '');
    assert.doesNotMatch(code, /\b(?:window\.)?(?:alert|prompt|confirm)\s*\(/, file);
  }
});

test('the repository tracks no symlinks', () => {
  // A worktree's shared web/node_modules link was once committed. npm ci on the deploy host replaced it,
  // the checkout went dirty, and every later deploy was refused until someone cleaned the host by hand.
  const root = fileURLToPath(new URL('../..', import.meta.url));
  const links = execFileSync('git', ['ls-files', '-s'], { cwd: root, encoding: 'utf8' })
    .split('\n')
    .filter((line) => line.startsWith('120000 '))
    .map((line) => line.split('\t')[1]);
  assert.deepEqual(links, [], 'commit real files; symlinks are machine-local and break other checkouts');
});

// Parse syntax so comments and string contents cannot hide a call or impersonate one.
// Exempt individual non-containment expressions, never whole source files.
const pathDisplayAndCheckoutCalls = new Set([
  "hud/VillageViews.tsx:BreakablePath:path.split('/')",
  "target-actions.ts:commonRepoParent:f.repoRoot.lastIndexOf('/')",
  "village-agents.ts:normalizeRelFile:s.startsWith(r + '/')",
  "village-agents.ts:fileTarget:text.startsWith(root + '/')",
]);

function containmentCalls(code: string, file: string) {
  const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true,
    file.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const initializers = new Map<string, ts.Expression[]>();
  const visit = (node: ts.Node, fn: (node: ts.Node) => void) => {
    fn(node);
    node.forEachChild(child => visit(child, fn));
  };
  visit(source, node => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const values = initializers.get(node.name.text) ?? [];
      values.push(node.initializer);
      initializers.set(node.name.text, values);
    }
  });
  const slashSuffix = (node: ts.Expression, seen = new Set<string>()): boolean => {
    if (ts.isStringLiteralLike(node)) return node.text.endsWith('/') && node.text !== '/' && !node.text.includes('://');
    if (ts.isTemplateExpression(node)) return node.templateSpans.at(-1)!.literal.text.endsWith('/');
    if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      return ts.isStringLiteralLike(node.right) && node.right.text === '/' || slashSuffix(node.right, seen);
    }
    if (ts.isParenthesizedExpression(node)) return slashSuffix(node.expression, seen);
    if (ts.isConditionalExpression(node)) return slashSuffix(node.whenTrue, seen) || slashSuffix(node.whenFalse, seen);
    if (!ts.isIdentifier(node) || seen.has(node.text)) return false;
    return (initializers.get(node.text) ?? []).some(value => slashSuffix(value, new Set([...seen, node.text])));
  };
  const violations: string[] = [];
  visit(source, node => {
    if (!ts.isCallExpression(node) || !ts.isPropertyAccessExpression(node.expression)) return;
    const method = node.expression.name.text, arg = node.arguments[0];
    if (!arg) return;
    const slash = ts.isStringLiteralLike(arg) && arg.text === '/';
    const groupingCall = slash && ['split', 'lastIndexOf', 'indexOf'].includes(method)
      || method === 'startsWith' && slashSuffix(arg);
    if (!groupingCall) return;
    let owner: ts.Node | undefined = node.parent;
    while (owner && !ts.isFunctionDeclaration(owner)) owner = owner.parent;
    const scope = owner && ts.isFunctionDeclaration(owner) ? owner.name?.text : '';
    const call = node.getText(source);
    if (!pathDisplayAndCheckoutCalls.has(`${file}:${scope}:${call}`)) violations.push(call);
  });
  return violations;
}

test('only village-grouping derives village containment from path strings', () => {
  // The guard must still see each syntactic form, or this test passes vacuously.
  for (const code of [
    "p.startsWith(dir + '/')", 'p?.startsWith(`${dir}/`)',
    "const prefix = dir + '/'; p.startsWith(prefix)",
    "const prefix = dir ? dir + '/' : ''; p.startsWith(prefix)",
    "p.split('/')[0]", "p.lastIndexOf('/')",
  ]) assert.ok(containmentCalls(code, 'new-feature.ts').length, code);
  assert.deepEqual(containmentCalls(`
    // p.startsWith(dir + '/')
    /* p.split('/')[0] */
    const prefix = 'managed:'; id.startsWith(prefix);
    url.startsWith('https://'); absolute.startsWith('/');
  `, 'unrelated.ts'), []);
  // Existing checkout helpers are not a file-wide escape hatch for new village logic.
  assert.equal(containmentCalls("function other() { return p.startsWith(dir + '/'); }", 'village-agents.ts').length, 1);

  const root = fileURLToPath(new URL('../src', import.meta.url));
  const walk = (dir: string): string[] => readdirSync(join(root, dir), { withFileTypes: true }).flatMap(entry => {
    const file = join(dir, entry.name);
    return entry.isDirectory() ? walk(file) : /\.(ts|tsx)$/.test(file) ? [file] : [];
  });
  for (const file of walk('')) {
    if (file === 'village-grouping.ts') continue;
    assert.deepEqual(containmentCalls(readFileSync(join(root, file), 'utf8'), file), [],
      `${file} must use village-grouping; display names use baseName`);
  }
});
function walkFiles(dir: string, ext: RegExp, base = ''): string[] {
  return readdirSync(join(dir, base), { withFileTypes: true }).flatMap(entry => {
    const rel = base ? `${base}/${entry.name}` : entry.name;
    return entry.isDirectory() ? walkFiles(dir, ext, rel) : ext.test(entry.name) ? [rel] : [];
  });
}

const SKIN_ID_COMPARE_LITERALS = new Set(['orbital', 'blueprint']);
const SKIN_VAR_RE = /(?:^|\.)(?:skinId|activeSkin\??\.id|theme)$/;
const SKIN_PLUMBING_FILES = new Set([
  'skin-contract.ts', 'skins-runtime.ts', 'skin-catalog.ts', 'skin-geometry.ts',
  'lighting/index.ts', 'lighting/geometry.ts', 'render-frame.ts', 'dev-handle.ts',
]);

function skinBranchViolations(code: string, file: string) {
  const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true,
    file.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const violations: string[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isPropertyAccessExpression(node)) {
      const prop = node.name.text;
      const exprText = node.expression.getText(source);
      if ((prop === 'mode' || prop === 'id') && /(?:^|\.)activeSkin\??$/.test(exprText)) {
        violations.push(node.getText(source));
      }
    }
    if (ts.isBinaryExpression(node) && [
      ts.SyntaxKind.EqualsEqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken,
      ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsToken,
    ].includes(node.operatorToken.kind)) {
      const checkPair = (a: ts.Expression, b: ts.Expression) => {
        if (!ts.isStringLiteralLike(b)) return;
        if (SKIN_ID_COMPARE_LITERALS.has(b.text) || (b.text === 'world' && SKIN_VAR_RE.test(a.getText(source)))) {
          violations.push(node.getText(source));
        }
      };
      checkPair(node.left, node.right);
      checkPair(node.right, node.left);
    }
    node.forEachChild(visit);
  };
  visit(source);
  return violations;
}

const RAW_COLOR_RE = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?)\s*\(/g;

function rawCssColorViolations(css: string) {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, '');
  return stripped.match(RAW_COLOR_RE) ?? [];
}

function rawInspectorColorViolations(code: string, file: string) {
  const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  const violations: string[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isStringLiteralLike(node) && RAW_COLOR_RE.test(node.text)) {
      RAW_COLOR_RE.lastIndex = 0;
      violations.push(node.text);
    }
    node.forEachChild(visit);
  };
  visit(source);
  return violations;
}

test('frontend stays theme-native repo-wide: no skin-ID switches in core/layers, no raw colors in feature CSS or HUD', () => {
  const srcRoot = fileURLToPath(new URL('../src', import.meta.url));
  for (const file of walkFiles(srcRoot, /\.(ts|tsx)$/)) {
    if (file.startsWith('skins/') || file.startsWith('generated/') || SKIN_PLUMBING_FILES.has(file)) continue;
    const code = readFileSync(join(srcRoot, file), 'utf8');
    assert.deepEqual(skinBranchViolations(code, file), [],
      `${file} must use skin hooks or semantic tokens (tokens.canvas / tokens.lighting) instead of branching on skin IDs`);
  }
  const themeCssOwners = new Set(['tokens.css', 'skin-chrome.css']);
  for (const file of walkFiles(srcRoot, /\.css$/)) {
    if (themeCssOwners.has(file)) continue;
    const css = readFileSync(join(srcRoot, file), 'utf8');
    assert.deepEqual(rawCssColorViolations(css), [],
      `${file} must use CSS custom properties (var(--...)); theme palettes belong in tokens.css or skin-chrome.css`);
  }
  for (const file of walkFiles(srcRoot, /\.tsx$/)) {
    if (!file.startsWith('hud/') && !file.endsWith('Inspector.tsx')) continue;
    const code = readFileSync(join(srcRoot, file), 'utf8');
    assert.deepEqual(rawInspectorColorViolations(code, file), [],
      `${file} must use semantic CSS tokens instead of raw color literals`);
  }
});

test('the theme-native guards catch activeSkin/skinId shortcuts and raw color literals while ignoring comments', () => {
  assert.equal(skinBranchViolations("const dark = g._env.state.activeSkin?.mode === 'dark';", 'render.ts').length, 1);
  assert.equal(skinBranchViolations("if (state.activeSkin.id === 'orbital') {}", 'render.ts').length, 2);
  assert.equal(skinBranchViolations("if (skinId === 'blueprint') {}", 'village-render.ts').length, 1);
  assert.equal(skinBranchViolations("if (skinId === 'world') {}", 'choreo.ts').length, 1);
  assert.equal(skinBranchViolations("if (regime === 'world') {}", 'agent-path.ts').length, 0);
  assert.equal(skinBranchViolations("// skinId === 'orbital'\nconst c = g.tokens.canvas.floor;", 'render.ts').length, 0);
  assert.equal(rawCssColorViolations('.wl-x { border-color: #c88543; }').length, 1);
  assert.equal(rawCssColorViolations('.wl-x { background: rgba(10, 17, 29, .86); }').length, 1);
  assert.equal(rawCssColorViolations('/* #fff */ .wl-x { color: var(--ink); border: 1px solid var(--line); }').length, 0);
  assert.equal(rawInspectorColorViolations('export const C = () => <div style={{ color: "#ff0000" }} />;', 'Inspector.tsx').length, 1);
  assert.equal(rawInspectorColorViolations('export const C = () => <div className="text-[var(--ink)]" />;', 'Inspector.tsx').length, 0);
});
