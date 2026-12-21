import type { WorldUpdate, WorldSource } from './model.js';
import { HostSession, type SessionOptions } from './session.js';

export type * from './model.js';
export type { Publication, ResyncRequest } from './feed.js';
export type { WorldDelta } from './patch.js';
export { HOST_PROTOCOL } from './protocol.js';
export { WorldFeed } from './feed.js';
export { toWorldSnapshot } from './project.js';

export interface WorldOptions extends SessionOptions {
  /** Location of the built embed.html. Relative URLs resolve against the host page. */
  url: string;
  source?: WorldSource;
}

function fromFrame(event: MessageEvent, frame: HTMLIFrameElement, url: URL) {
  return event.origin === url.origin && frame.contentWindow && event.source === frame.contentWindow;
}

function mountFrame(url: URL) {
  if (!['https:', 'http:'].includes(url.protocol)) throw new Error('World needs an HTTP(S) URL');
  const frame = document.createElement('iframe');
  frame.title = 'zeroshot World';
  frame.referrerPolicy = 'origin';
  frame.src = url.href;
  frame.width = frame.height = '100%';
  frame.style.border = '0';
  return frame;
}

/** One mount owns one authorized scope. Destroy it before changing viewers or organizations. */
export function createWorld(container: HTMLElement, options: WorldOptions) {
  const url = new URL(options.url, document.baseURI);
  const frame = mountFrame(url);
  let disposed = false;
  let unsubscribe: (() => void) | undefined;
  const session = new HostSession(options, (type, payload) => {
    if (!disposed) frame.contentWindow?.postMessage({ type: 'zeroshot-world:' + type, payload }, url.origin);
  });

  function update(data: WorldUpdate) {
    if (!disposed) session.update(data);
  }

  function receive(event: MessageEvent) {
    if (!disposed && fromFrame(event, frame, url)) session.receive(event.data);
  }

  function destroy() {
    if (disposed) return;
    disposed = true;
    window.removeEventListener('message', receive);
    frame.remove();
    session.close();
    unsubscribe?.();
  }

  window.addEventListener('message', receive);
  try {
    container.appendChild(frame);
    unsubscribe = options.source?.(update);
  } catch (error) {
    destroy();
    throw error;
  }
  return { frame, update, destroy };
}
export { createRunSource, RunHistoryError, type RunAdapter, type RunEvidence, type RunHistoryFailure } from './source.js';
export { WorldViewCache } from './read.js';
export type { WorldRead, ViewIdentity, ViewPosition, ReadCursor } from '../generated/world-read-v1.js';
