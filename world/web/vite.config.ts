import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import { randomBytes } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const target = process.env.ZEROSHOT_WORLD_TARGET ?? 'http://127.0.0.1:4180';

// Vite injects the layer styles (including factory signs) into style tags
// during development. Authorize only Vite's tagged styles, never the bundle.
const devNonce = randomBytes(18).toString('base64');

function reachedFromEmbed(
  id: string,
  getModuleInfo: (id: string) => { importers: readonly string[]; dynamicImporters: readonly string[] } | null,
) {
  const seen = new Set<string>();
  const queue = [id];
  while (queue.length) {
    const cur = queue.pop()!;
    if (seen.has(cur)) continue;
    seen.add(cur);
    if (cur.endsWith('/web/src/embed.ts') || cur.endsWith('/web/embed.html')) return true;
    const info = getModuleInfo(cur);
    if (!info) continue;
    queue.push(...info.importers, ...info.dynamicImporters);
  }
  return false;
}

export default defineConfig({
  root: fileURLToPath(new URL('.', import.meta.url)),
  plugins: [react(), tailwindcss(), {
    name: 'world-dev-styles',
    apply: 'serve',
    config: () => ({ html: { cspNonce: devNonce } }),
    transformIndexHtml: html => html.replace("style-src 'self'", `style-src 'self' 'nonce-${devNonce}'`),
  }],
  base: './',
  appType: 'mpa',
  build: {
    modulePreload: { polyfill: false },
    cssCodeSplit: false,
    outDir: 'dist',
    emptyOutDir: true,
    rollupOptions: {
      preserveEntrySignatures: 'strict',
      input: {
        standalone: fileURLToPath(new URL('./index.html', import.meta.url)),
        embed: fileURLToPath(new URL('./embed.html', import.meta.url)),
        'ui/iso-kit': fileURLToPath(new URL('./src/iso-kit.ts', import.meta.url)),
        'ui/skin-contract': fileURLToPath(new URL('./src/skin-contract.ts', import.meta.url)),
        'ui/skins/world': fileURLToPath(new URL('./src/skins/world.ts', import.meta.url)),
        'ui/skins/orbital': fileURLToPath(new URL('./src/skins/orbital.ts', import.meta.url)),
        'ui/skins/blueprint': fileURLToPath(new URL('./src/skins/blueprint.ts', import.meta.url)),
      },
      output: {
        // Keep the public skin entry points, let the hosted viewer fetch its shared code in one request,
        // and keep standalone-only modules out of the shared viewer chunk so embed.html never downloads them.
        manualChunks(id, { getModuleInfo }) {
          if (/\/web\/src\/skins\/orbital(?:-ground|-structures|-terrain)?\.ts$/.test(id)) return 'orbital-art';
          if (id.endsWith('/web/src/skins/blueprint.ts')) return 'blueprint-art';
          // The video encoder loads only when a timelapse is exported.
          if (id.endsWith('/web/src/video-export.ts')) return 'video-export';
          if (id.includes('/web/src/') && /\.(?:ts|tsx)$/.test(id) && !/\/(?:main|embed|iso-kit|skin-contract)\.ts$/.test(id)) {
            if (reachedFromEmbed(id, getModuleInfo)) return 'world';
          }
        },
        entryFileNames: (chunk) =>
          chunk.name.startsWith('ui/') ? `${chunk.name}.js` : 'assets/[name]-[hash].js',
      },
    },
  },
  server: {
    host: '127.0.0.1',
    port: 5174,
    strictPort: true,
    proxy: {
      '/status.json': target,
      '/skins.json': target,
      '/user-skins': target,
      // Preserve the browser's Host so the loopback server can verify POST origins.
      '/api': { target, changeOrigin: false },
    },
  },
});
