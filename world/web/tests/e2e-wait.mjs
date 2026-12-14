import assert from 'node:assert/strict';

/** Behaviour checks run in one skin; E2E_ALL_SKINS=1 runs all three. */
export const ALL_SKINS = ['world', 'orbital', 'blueprint'];
export const skinsFor = skin => (process.env.E2E_ALL_SKINS ? ALL_SKINS : [skin]);

export async function waitFor(cdp, expression, message, timeoutMs = 8000) {
  for (const deadline = Date.now() + timeoutMs; Date.now() < deadline;) {
    if (await cdp.eval(expression).catch(() => false)) return;
    await new Promise(r => setTimeout(r, 50));
  }
  assert.fail(message);
}
