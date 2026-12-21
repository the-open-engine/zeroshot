/** The town hall's release banner: a pole at the hall's corner flying the newest version. Skins only restyle it. */
import { toScreen } from '../../iso-primitives';
import type { LayerGeometry } from '../types';
import type { PlacedRelease } from './model';

export interface BannerStyle {
  pole: string;
  finial: string;
  cloth: string;
  /** Muted cloth, border and ink for prereleases, so a canary reads as a minor note in every skin. */
  prereleaseCloth: string;
  prereleaseBorder: string;
  prereleaseInk: string;
  border: string;
  trim: string | null;
  ink: string;
  more: string;
  glow: string;
  /** Swallowtail fly end for a cloth banner, square for a panel. */
  swallowtail: boolean;
  font: string;
}

const FONT = '"Spline Sans", system-ui, sans-serif';
const BANNER_H = 15;
/** Pole height in projected pixels: beside the hall wall and below its crown in every skin, as the town grows. */
export function bannerPoleZ(maturity: number) { return 24 + 34 * Math.min(1.2, Math.max(0, maturity)); }
export function bannerScale(scale: number) { return Math.max(0.55, Math.min(1.3, scale)); }
/** A quick pop that peaks early and eases back to rest. */
export function flashEnvelope(progress: number) { return Math.sin(Math.PI * Math.min(1, Math.sqrt(Math.max(0, progress)))); }

export const WORLD_BANNER: BannerStyle = {
  pole: '#4a3d30', finial: '#d4a23a', cloth: '#2d4f7a', prereleaseCloth: '#7b8088', prereleaseBorder: '#4f545b',
  prereleaseInk: '#f4f2ec', border: '#1d2f47',
  trim: '#e2bf62', ink: '#fff8e6', more: '#f3d78c', glow: 'rgba(255,214,120,.95)', swallowtail: true, font: FONT,
};

/** Banner measurements in screen pixels at the current zoom and pop, so text is set at its real size. */
interface Cloth { s: number; w: number; h: number; tail: number; textW: number; more: string; font: string; moreFont: string }

/** Font sizes snap to half pixels: a fractional size under a canvas transform spaces glyphs unevenly. */
const px = (size: number) => Math.max(5, Math.round(size * 2) / 2);

function measureCloth(ctx: CanvasRenderingContext2D, item: PlacedRelease, style: BannerStyle, s: number): Cloth {
  const font = `700 ${px(10.5 * s)}px ${style.font}`, moreFont = `600 ${px(8.5 * s)}px ${style.font}`;
  ctx.font = font;
  const textW = ctx.measureText(item.text).width;
  const more = item.more > 0 ? `+${item.more}` : '';
  ctx.font = moreFont;
  const moreW = more ? ctx.measureText(more).width + 5 * s : 0;
  return { s, w: 12 * s + textW + moreW, h: BANNER_H * s, tail: style.swallowtail ? 5 * s : 0, textW, more, font, moreFont };
}

function clothPath(ctx: CanvasRenderingContext2D, { s, w, h, tail }: Cloth) {
  ctx.beginPath();
  ctx.moveTo(s, -s); ctx.lineTo(w + tail, -s);
  if (tail) ctx.lineTo(w, h / 2 - s);
  ctx.lineTo(w + tail, h - s); ctx.lineTo(s, h - s); ctx.closePath();
}

/** Cloth, glow while highlighted, and gold trim on stable releases. */
function paintCloth(ctx: CanvasRenderingContext2D, item: PlacedRelease, style: BannerStyle, opts: { cloth: Cloth; e: number }) {
  const { cloth, e } = opts;
  clothPath(ctx, cloth);
  ctx.save();
  if (e > 0) { ctx.shadowColor = style.glow; ctx.shadowBlur = 16 * e * cloth.s; }
  else { ctx.shadowColor = 'rgba(0,0,0,.28)'; ctx.shadowBlur = 3 * cloth.s; ctx.shadowOffsetY = cloth.s; }
  ctx.fillStyle = item.prerelease ? style.prereleaseCloth : style.cloth;
  ctx.fill();
  ctx.restore();
  ctx.strokeStyle = e > 0 ? style.glow : item.prerelease ? style.prereleaseBorder : style.border; ctx.lineWidth = Math.max(0.75, cloth.s); ctx.stroke();
  if (!style.trim || item.prerelease) return;
  const { s, w, h, tail } = cloth;
  ctx.strokeStyle = style.trim;
  ctx.beginPath(); ctx.moveTo(2 * s, 1.5 * s); ctx.lineTo(w + tail - 2 * s, 1.5 * s); ctx.moveTo(2 * s, h - 3.5 * s); ctx.lineTo(w + tail - 2 * s, h - 3.5 * s); ctx.stroke();
}

/** Text is laid at its real pixel size on whole pixels, never scaled afterwards. */
function paintText(ctx: CanvasRenderingContext2D, item: PlacedRelease, style: BannerStyle, cloth: Cloth) {
  const x = Math.round(6 * cloth.s), y = Math.round(cloth.h / 2 - 0.5 * cloth.s);
  ctx.textBaseline = 'middle'; ctx.textAlign = 'left';
  ctx.fillStyle = item.prerelease ? style.prereleaseInk : style.ink; ctx.font = cloth.font;
  ctx.fillText(item.text, x, y);
  if (!cloth.more) return;
  ctx.fillStyle = style.more; ctx.font = cloth.moreFont;
  ctx.fillText(cloth.more, Math.round(x + cloth.textW + 5 * cloth.s), y);
}

/** Where the banner hangs and how big it is, shared by painting and hit testing. */
export function bannerFrame(ctx: CanvasRenderingContext2D, cam: LayerGeometry['cam'], item: PlacedRelease, style: BannerStyle) {
  const e = item.flash === null ? 0 : flashEnvelope(item.flash);
  const [tx, ty] = toScreen(cam, item.x, item.y, bannerPoleZ(item.maturity));
  ctx.save();
  const cloth = measureCloth(ctx, item, style, bannerScale(cam.scale) * (1 + 0.16 * e));
  ctx.restore();
  return { tx: Math.round(tx), ty: Math.round(ty), e, cloth };
}

export function paintBanner(g: LayerGeometry, item: PlacedRelease, style: BannerStyle) {
  const ctx = g.ctx;
  const { tx, ty, e, cloth } = bannerFrame(ctx, g.cam, item, style);
  const [bx, by] = toScreen(g.cam, item.x, item.y, 0);
  ctx.save();
  ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0);
  ctx.strokeStyle = style.pole; ctx.lineWidth = Math.max(1.2, 1.8 * bannerScale(g.cam.scale)); ctx.lineCap = 'round';
  ctx.beginPath(); ctx.moveTo(bx, by); ctx.lineTo(tx, ty - 3 * cloth.s); ctx.stroke();
  ctx.translate(tx, ty);
  paintCloth(ctx, item, style, { cloth, e });
  paintText(ctx, item, style, cloth);
  ctx.fillStyle = e > 0 ? style.glow : style.finial;
  ctx.beginPath(); ctx.arc(0, -3 * cloth.s, (2 + e) * cloth.s, 0, Math.PI * 2); ctx.fill();
  ctx.restore();
}

export function drawRelease(g: LayerGeometry, item: PlacedRelease, _t: number) {
  paintBanner(g, item, WORLD_BANNER);
}
