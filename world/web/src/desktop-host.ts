/** Native shell capabilities only. All map data continues through LoopbackTransport. */
import { downloadRecording, showSaveStatus } from './download-recording';

export { showSaveStatus };

interface DesktopHost {
  saveVideo(bytes: ArrayBuffer, name: string): Promise<string>;
}

declare global { interface Window { readonly __ZEROSHOT_DESKTOP__?: DesktopHost } }

export function desktopHost() {
  return typeof window === 'undefined' ? undefined : window.__ZEROSHOT_DESKTOP__;
}

/** A WebView may silently discard blob downloads, so native saving is explicit. */
export async function saveRecording(blob: Blob, name: string) {
  const label = blob.type === 'image/png' ? 'PNG' : 'Video';
  const host = desktopHost();
  if (host) {
    if (blob.size > 256 * 1024 * 1024) throw new Error('Capture exceeds the desktop 256 MiB save limit.');
    const path = await host.saveVideo(await blob.arrayBuffer(), name);
    showSaveStatus(`${label} saved to ${path}`);
    return;
  }
  downloadRecording(blob, name);
}
