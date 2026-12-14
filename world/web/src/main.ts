import { ScopeEditView } from './hud/ScopeEditView';
import { ScopeAddRepoView } from './hud/ScopeAddRepoView';
import { saveRecording } from './desktop-host';
import './layers/styles';
import { bootWorldApp } from './app';
import { installDevHandle } from './dev-handle';
import { installRenderRunner } from './render-runner';
import { readSnapshot } from './snapshot-contract.js';
import { LoopbackTransport } from './transport';
import { SnapshotTransport } from './snapshot-transport';

const snapshotUrl = new URLSearchParams(location.search).get('snapshot');
const transport = snapshotUrl === null ? new LoopbackTransport() : new SnapshotTransport(snapshotUrl);
const preview = readInitialSnapshot();
const initial = snapshotUrl === null ? preview : undefined;
if (initial && transport instanceof LoopbackTransport) transport.applyHost(initial);
bootWorldApp(transport, initial, (app, loop, signal) => {
  installDevHandle(app, loop, signal);
  installRenderRunner(app, loop);
}, { ScopeEditView, ScopeAddRepoView, saveRecording });

function readInitialSnapshot(): import('./types').WorldSnapshot | undefined {
  const node = document.getElementById('world-bootstrap');
  const text = node?.textContent;
  node?.remove();
  if (!text) return;
  try {
    return readSnapshot(JSON.parse(text));
  } catch { /* The regular status request also works without a preview. */ }
}
