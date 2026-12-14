import { readWorldEvents, type WorldEvent } from './event-source';

const ports = new Set<MessagePort>();
let status: WorldEvent | undefined;
let close: (() => void) | undefined;

function broadcast(event: WorldEvent) {
  if (event.type === 'status') status = event;
  if (event.type === 'error') status = undefined;
  for (const port of ports) port.postMessage(event);
}

// The name scopes the feed to its absolute endpoint, including a reverse proxy's mount path.
self.addEventListener('connect', (event: Event) => {
  const port = (event as MessageEvent).ports[0];
  ports.add(port);
  close ??= readWorldEvents(self.name, broadcast);
  if (status) port.postMessage(status);
  const disconnect = () => {
    ports.delete(port);
    port.close();
    if (ports.size) return;
    close?.();
    close = undefined;
    status = undefined;
  };
  port.onmessage = disconnect;
  port.addEventListener('close', disconnect, { once: true });
});
