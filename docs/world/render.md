---
description: 'Render a local Git repository history replay as an MP4 video using zeroshot world render and headless Chrome or Chromium.'
---

# Export a video

Run `zeroshot world render` inside a Git checkout to write `replay.mp4` in your current directory.
It uses headless Chrome or Chromium and prints the output path when the file is ready. If the
browser is installed in a non-standard location, set `CHROME_BIN` or pass `--chrome PATH`. Use a
browser build with H.264 support.

```bash
zeroshot world render
zeroshot world render . ../client --title "Server and client" -o together.mp4
zeroshot world render --skin world --size 1080p --duration 30 --fps 30 -o landscape.mp4
```

Existing files are never overwritten; choose a new output name for each export.

## Options

| Option               | Default      | Description                                                              |
| -------------------- | ------------ | ------------------------------------------------------------------------ |
| `[PATH]...`          | `.`          | One or more local Git checkouts to include                               |
| `-o`, `--out FILE`   | `replay.mp4` | Output MP4 path (fails if the file already exists)                       |
| `--size SIZE`        | `square`     | Video dimensions: `square`, `vertical`, `720p`, `1080p`, `4k` or `WxH`   |
| `--skin SKIN`        | `blueprint`  | Built-in map theme: `blueprint`, `world` or `orbital`                    |
| `--duration SECONDS` | `15`         | Clip duration in seconds (`1` to `600`)                                  |
| `--fps FPS`          | `30`         | Frames per second (`1` to `120`)                                         |
| `--title TEXT`       | —            | Title shown in the upper left above the map                              |
| `--watermark TEXT`   | —            | Credit shown in the lower left during the final hold                     |
| `--chrome PATH`      | —            | Chrome or Chromium executable (overrides `CHROME_BIN` and system lookup) |

See the [CLI reference](../zeroshot-cli.md#zeroshot-world-render) for the full command synopsis.

## Framing, pacing and version tags

The default is a 15-second square Blueprint video at 1080 × 1080 and 30 fps. The map fills the
frame, with repository labels and the month and year in the lower right. The camera makes room as
the map expands and holds its position while the buildings fit. Playback spreads time across
sampled Git trees, giving busier periods a little more time. The final map holds for two seconds.

A single-repository video shows version tags beside the date. World follows the first parent of
the replayed branch and recognizes tags such as `v1.2.3`, `1.2.3` and `v2.0.0-alpha.1`. The date
tracks the tagged commit; package publication dates can differ. A brief highlight marks each
change. If versions change too quickly to read, only the last one appears during the final hold.
Missing tags and multi-repository videos leave the date on its own.

## Scope and privacy

Only the selected local checkouts contribute. The export skips workspace discovery, factory feeds,
zeroshot runs and external agent sessions. Repository and folder names can appear on the map, so
review the video before sharing it.

Use `zeroshot world ./render` if you want to open the interactive player for a directory named
`render`.

## Advanced rendering from source

The standalone `zeroshot-world` binary in the repository's `world/` Cargo workspace exposes
additional headless rendering controls—including WebM, GIF, PNG still and frame-sequence outputs,
remote repository URLs and `@org` discovery (`--max-repos`), `--subdir` monorepo scoping, custom
lighting/camera scripts and declarative JSON configs. Build the web assets and run the standalone
binary from a repository checkout:

```bash
npm --prefix world/web ci --ignore-scripts
npm --prefix world/web run build
cargo run --locked --manifest-path world/Cargo.toml --bin zeroshot-world -- render --help
```

See [`world/README.md`](https://github.com/the-open-engine/zeroshot/blob/main/world/README.md) for
toolchain requirements and workspace test commands.
