/** One history stream per map origin. Older webviews use one feed per page. */
import { readWorldEvents, type WorldEvent } from './event-source';

function connect(receive: (event: WorldEvent) => void) {
  const url = new URL('api/events', document.baseURI).href;
  if (typeof SharedWorker === 'undefined') return readWorldEvents(url, receive);
  try {
    const worker = new SharedWorker(new URL('./world-events-worker.ts', import.meta.url), { name: url });
    worker.port.onmessage = (event: MessageEvent<WorldEvent>) => receive(event.data);
    let close = () => {
      worker.onerror = null;
      worker.port.onmessage = null;
      worker.port.postMessage('disconnect');
      worker.port.close();
    };
    worker.onerror = () => {
      close();
      receive({ type: 'error', data: '' });
      close = readWorldEvents(url, receive);
    };
    return () => close();
  } catch {
    return readWorldEvents(url, receive);
  }
}

export class WorldEvents {
  private listeners = new Set<(event: WorldEvent) => void>();
  private close?: () => void;

  private start = () => {
    this.close ??= connect(event => this.listeners.forEach(receive => receive(event)));
  };

  private stop = () => {
    this.close?.();
    this.close = undefined;
  };

  subscribe(receive: (event: WorldEvent) => void) {
    if (typeof EventSource === 'undefined') return () => {};
    if (!this.listeners.size) {
      window.addEventListener('pagehide', this.stop);
      window.addEventListener('pageshow', this.start);
    }
    this.listeners.add(receive);
    this.start();
    return () => {
      this.listeners.delete(receive);
      if (this.listeners.size) return;
      this.stop();
      window.removeEventListener('pagehide', this.stop);
      window.removeEventListener('pageshow', this.start);
    };
  }
}
