import assert from 'node:assert/strict';
import test from 'node:test';
import { chooseGround, isSoftwareRenderer, readGroundSetting } from '../src/ground/choose';
import { buildGround } from '../src/ground/index';

const GPU = 'ANGLE (Apple, ANGLE Metal Renderer: Apple M3 Pro, Unspecified Version)';
const SWIFTSHADER = 'ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)';
const pick = (choice: { composer: string; shader: string }) => `${choice.composer} ${choice.shader}`;

test('auto draws the whole viewport on a GPU and reusable tiles on a software renderer', () => {
  assert.equal(pick(chooseGround('auto', { webgl2: true, renderer: GPU })), 'viewport webgl');
  assert.equal(pick(chooseGround('auto', { webgl2: true, renderer: SWIFTSHADER })), 'tiles cpu', 'JavaScript beats reading tiles back from a software renderer');
  assert.equal(pick(chooseGround('auto', { webgl2: true, renderer: 'llvmpipe (LLVM 17.0.6, 256 bits)' })), 'tiles cpu');
  assert.equal(pick(chooseGround('auto', { webgl2: true })), 'viewport webgl', 'a browser that hides the GPU name is trusted');
  assert.match(chooseGround('auto', { webgl2: true, renderer: SWIFTSHADER }).reason, /SwiftShader.*CPU/);
});

test('a setting overrides the probe, except for what the browser cannot do', () => {
  assert.equal(pick(chooseGround('viewport', { webgl2: true, renderer: SWIFTSHADER })), 'viewport webgl');
  assert.equal(pick(chooseGround('tiles', { webgl2: true, renderer: GPU })), 'tiles webgl');
  assert.equal(pick(chooseGround('tiles', { webgl2: true, renderer: SWIFTSHADER })), 'tiles cpu');
  assert.equal(pick(chooseGround('viewport', { webgl2: false })), 'tiles cpu');
  assert.equal(pick(chooseGround('viewport', { webgl2: true, renderer: GPU, viewportSurfaces: false })), 'tiles webgl');
  assert.equal(pick(chooseGround('auto', { webgl2: true, renderer: GPU, viewportSurfaces: false })), 'tiles webgl');
});

test('a capture shades the viewport once per frame wherever WebGL2 can, whatever the screen uses', () => {
  assert.equal(pick(chooseGround('auto', { webgl2: true, renderer: SWIFTSHADER }, 'capture')), 'viewport webgl');
  assert.equal(pick(chooseGround('tiles', { webgl2: true, renderer: GPU }, 'capture')), 'viewport webgl');
  assert.equal(pick(chooseGround('auto', { webgl2: true, viewportSurfaces: false }, 'capture')), 'tiles webgl');
  assert.equal(pick(chooseGround('auto', { webgl2: false }, 'capture')), 'tiles cpu');
});

test('software renderers are recognised by the names browsers report', () => {
  for (const name of [SWIFTSHADER, 'llvmpipe', 'softpipe', 'Microsoft Basic Render Driver', 'lavapipe']) assert.ok(isSoftwareRenderer(name), name);
  for (const name of [GPU, 'Apple GPU', 'ANGLE (NVIDIA, NVIDIA GeForce RTX 4090 Direct3D11 vs_5_0 ps_5_0, D3D11)', '']) assert.ok(!isSoftwareRenderer(name), name);
});

test('?ground= wins over the saved setting, and anything unknown reads as auto', () => {
  assert.equal(readGroundSetting('?ground=tiles', 'viewport'), 'tiles');
  assert.equal(readGroundSetting('?skin=world', 'viewport'), 'viewport');
  assert.equal(readGroundSetting('', null), 'auto');
  assert.equal(readGroundSetting('?ground=fast', null), 'auto');
});

test('without WebGL2 the ground shades tiles in JavaScript and is never lost', () => {
  const ground = buildGround('viewport');
  assert.equal(pick(ground.choice), 'tiles cpu');
  assert.equal(ground.tileShader.kind, 'cpu');
  assert.equal(ground.lost(), false);
});
