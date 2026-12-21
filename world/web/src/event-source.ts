export type WorldEvent = { type: 'status' | 'error'; data: string };

export function readWorldEvents(url: string, receive: (event: WorldEvent) => void) {
  const source = new EventSource(url);
  source.addEventListener('status', event => receive({ type: 'status', data: event.data }));
  source.onerror = () => receive({ type: 'error', data: '' });
  return () => source.close();
}
