# Zeroshot README visuals

The [repository README](../../README.md) uses the `zeroshot-lockup.png` masthead, branded SVG
badges (`badges/*.svg` and the `readme-badges` branch), the animated example graph (with
reduced-motion stills), the landing-page README demo comparison
(`../assets/landing-page-before-after.webp`), the Boreal before-and-after comparison
(`../assets/boreal-before-after.webp`), and the graph mechanisms strip
(`../assets/graph-mechanisms.png`). All use the light palette on GitHub. The [docs home](../index.md)
embeds the graph as animated SVGs. See the [design guide](../../ui/DESIGN.md) for typography and
colors.

## README badges

`scripts/readme-badges.js` renders the two-tier README badge strip using the warm paper palette
(`#FAF7F1`), hand-drawn `.sketch-frame` geometry from `zeroshot.sh` (rust `#C2240C` for GitHub
stars, Discord blue `#5865F2` for community members), and hairline metadata pills (`#D9D2C5`).

- Static badges (`badges/website.svg`, `badges/docs.svg`, `badges/license.svg`) live in this
  repository. Regenerate them with:

  ```sh
  node scripts/readme-badges.js --mode static
  ```

- Dynamic badges (`stars.svg`, `discord.svg`, `npm.svg`, `pypi.svg`) are refreshed by
  `.github/workflows/readme-badges.yml` on a 6-hour schedule, on releases, and whenever the
  generator changes, and published to the orphan `readme-badges` branch.

## Example graph

The [landing page](https://zeroshot.sh/engine/#one-graph) owns the issue-to-merge drawing. The current
freeze comes from `zeroshot-landing-page` commit `10cffbe` (November 10, 2026). To refresh it,
check out the deployed revision of the [landing page repository](https://github.com/the-open-engine/zeroshot-landing-page)
and run these commands from the Zeroshot repository root. The GIF renderer requires FFmpeg on `PATH`.

```sh
npm install --prefix /tmp/open-engine-banner-tools playwright@1.61.0
/tmp/open-engine-banner-tools/node_modules/.bin/playwright install chromium
export NODE_PATH=/tmp/open-engine-banner-tools/node_modules
python3 docs/brand/freeze-example-graph.py ../zeroshot-landing-page .
node docs/brand/render-example-graph.cjs
```

The freeze writes wide and tall SVGs to `diagram-sources/` and `../overrides/partials/`. The
renderer writes GIFs and reduced-motion PNGs for both layouts and themes to `../assets/`. Record
the new source revision here when refreshing the drawing.

## Workflow diagrams

The [first-run guide](../getting-started/first-run.md) uses `zeroshot-workflow.svg` and
`zeroshot-workflow-mobile.svg`. The README uses `zeroshot-workflow-bugfix.svg` for the
reproduce-first bugfix example, alongside `zeroshot-workflow-release.svg` and
`zeroshot-workflow-api.svg` / `zeroshot-workflow-api-mobile.svg`. Keep the API routes in sync with
[the example for agents](../llms.txt). Edit the labeled SVGs in `diagram-sources/`, then regenerate
the outlined copies in `../assets/`. The exporter preserves accessible labels.

```sh
python3 -m venv /tmp/open-engine-diagram-tools
/tmp/open-engine-diagram-tools/bin/pip install fonttools==4.63.0
/tmp/open-engine-diagram-tools/bin/python docs/brand/outline-diagrams.py
```

The `zeroshot-demo` GIFs come from the [shared animation source](https://github.com/the-open-engine/assets/tree/main/compositions/zeroshot-readme).
The older `product-graph-*` exports come from the [product page](https://zeroshot.sh/engine/#topology).
With `NODE_PATH` and FFmpeg set up as above, `node docs/brand/render-product-graphs.cjs` renders
both feature GIFs from their frozen SVGs.

## Re-render a masthead, banner or social image

The HTML sources use local fonts and images, except Spline Sans in `zeroshot-og.html`, which loads
from Google Fonts. With the Playwright installation above, run the following from the repository
root. Substitute the source, selector, output and viewport for the asset you need. Append `light` or
`dark` for a social image.

```sh
node - docs/brand/zeroshot-lockup.html '#lockup' docs/brand/zeroshot-lockup.png 840 104 <<'JS'
const { chromium } = require('playwright');
const { pathToFileURL } = require('node:url');
const { resolve } = require('node:path');
const [source, selector, output, width, height, theme] = process.argv.slice(2);
(async () => {
  const browser = await chromium.launch();
  try {
    const viewport = { width: Number(width), height: Number(height) };
    const page = await browser.newPage({ viewport, deviceScaleFactor: 2 });
    await page.goto(pathToFileURL(resolve(source)).href);
    if (theme) await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
    await page.evaluate(async () => {
      await document.fonts.ready;
      if ([...document.fonts].some(font => font.status === 'error') ||
          [...document.images].some(image => !image.naturalWidth)) throw new Error('Asset failed to load');
    });
    await page.locator(selector).screenshot({ path: output, omitBackground: true });
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
JS
```

| Source under `docs/brand/`        | Element                                | Output                                                               | Viewport   |
| --------------------------------- | -------------------------------------- | -------------------------------------------------------------------- | ---------- |
| `zeroshot-lockup.html`            | `#lockup`                              | `zeroshot-lockup.png`                                                | 840 × 104  |
| `landing-page-before-after.html`  | `#landing-page`                        | `../assets/landing-page-before-after.webp` (via PNG + `cwebp -q 90`) | 840 × 720  |
| `boreal-before-after.html`        | `#boreal`                              | `../assets/boreal-before-after.webp` (via PNG + `cwebp -q 90`)       | 840 × 500  |
| `graph-mechanisms.html`           | `#mechanisms`                          | `../assets/graph-mechanisms.png`                                     | 840 × 600  |
| `zeroshot-hero-{light,dark}.html` | `.hero`                                | Matching `zeroshot-hero-*.png`                                       | 1280 × 400 |
| `zeroshot-hero-mobile.html`       | `.hero`                                | `zeroshot-hero-mobile.png`                                           | 561 × 701  |
| `social/buttons.html`             | `#discord-cta`, `#zeroshot-site`, `#x` | `social/<id>-<theme>.png`                                            | 480 × 160  |
| `social/starred-by.html`          | `.strip`                               | `social/starred-by-<theme>.png`                                      | 1100 × 300 |
| `zeroshot-og.html`                | `.og`                                  | `zeroshot-og.png`                                                    | 1200 × 630 |

## Asset provenance

- The mascot in `assets/oec-mascot.png` comes from [The Open Engine](https://theopenengine.com/landing/oec-mascot.png).
- `assets/` contains [Fraunces](https://github.com/google/fonts/tree/main/ofl/fraunces),
  [Reenie Beanie](https://github.com/google/fonts/tree/main/ofl/reeniebeanie),
  [Spline Sans](https://github.com/google/fonts/tree/main/ofl/splinesans) and
  [Caveat](https://github.com/google/fonts/tree/main/ofl/caveat), with their SIL Open Font Licenses.
- `assets/fraunces.ttf` is a modified Fraunces SemiBold, and `assets/fraunces-latin.woff2` and
  `assets/fraunces-italic-latin.woff2` are the same change to the variable roman and italic Latin
  subsets: f, j and their ligatures have a plain stem and hook instead of ball terminals. Keep that
  change when updating the font from upstream.
- The landing-page comparison stills (`assets/landing-claude-code.webp`,
  `assets/landing-claude-code-standards.webp`, `assets/landing-zeroshot.webp`) come from
  `zeroshot-landing-page` commit `d953af3` (December 28, 2026):
  `public/ui-test/{claude-code,claude-code-standards,zeroshot}/index.html`, captured in Playwright
  at `390 × 844` light mode (`deviceScaleFactor: 2`, `reducedMotion: 'reduce'`) and saved with
  `cwebp -lossless`.
- The Boreal flight-game stills (`assets/boreal-original.jpg`, `assets/boreal-reviewed.jpg`) and
  the six mechanism SVGs in `graph-mechanisms.html` come from `zeroshot-landing-page` commit
  `ead599b` (December 14, 2026): `public/boreal/{original,reviewed}.jpg`,
  `partials/graph-{map,nested,ask}.html`, and `partials/example-graphs.html`
  (`votes`, `peers`, `wait`).
- The [starred-by strip](social/starred-by.html) names companies that individual stargazers listed
  on their GitHub profiles. Its marks come from Simple Icons (CC0), including the v11 Amazon and
  Microsoft marks.
