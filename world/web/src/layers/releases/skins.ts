/** Orbital and Blueprint versions of the release banner: same pole, panel and timing, skin-native colors. */
import type { SkinGeometry } from '../../skin-geometry';
import type { PlacedRelease } from './model';
import { WORLD_BANNER, paintBanner, type BannerStyle } from './render';

const ORBITAL_BANNER: BannerStyle = {
  ...WORLD_BANNER, pole: '#38d9f5', finial: '#38e089', cloth: 'rgba(10,17,29,.92)', prereleaseCloth: 'rgba(24,32,44,.86)',
  prereleaseBorder: 'rgba(154,180,204,.55)', prereleaseInk: '#9ab4cc',
  border: '#38d9f5', trim: null, ink: '#e5f5ff', more: '#38e089', glow: 'rgba(56,224,137,.95)', swallowtail: false,
};

const BLUEPRINT_BANNER: BannerStyle = {
  ...WORLD_BANNER, pole: '#56ccff', finial: '#4ae89a', cloth: 'rgba(7,20,39,.94)', prereleaseCloth: 'rgba(14,28,46,.86)',
  prereleaseBorder: 'rgba(130,170,205,.5)', prereleaseInk: '#8fb1cc',
  border: '#56ccff', trim: null, ink: '#d8f1ff', more: '#4ae89a', glow: 'rgba(74,232,154,.95)', swallowtail: false,
};

export function drawOrbitalRelease(g: SkinGeometry, item: PlacedRelease) { paintBanner(g, item, ORBITAL_BANNER); }
export function drawBlueprintRelease(g: SkinGeometry, item: PlacedRelease) { paintBanner(g, item, BLUEPRINT_BANNER); }
