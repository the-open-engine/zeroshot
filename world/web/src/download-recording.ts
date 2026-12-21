/** Browser blob download and transient save status banner (shared by viewer and standalone). */

let statusTimer: ReturnType<typeof setTimeout> | undefined;

export function showSaveStatus(message: string) {
  if (typeof document === 'undefined') return;
  let status = document.getElementById('recording-save-status');
  if (!status) {
    status = document.createElement('div');
    status.id = 'recording-save-status';
    status.setAttribute('role', 'status');
    document.getElementById('workspace')?.appendChild(status);
  }
  status.textContent = message;
  clearTimeout(statusTimer);
  statusTimer = setTimeout(() => status?.remove(), 6000);
}

export function downloadRecording(blob: Blob, name: string) {
  const label = blob.type === 'image/png' ? 'PNG' : 'Video';
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  try {
    document.body.appendChild(a);
    a.click();
    if (label === 'PNG') showSaveStatus('PNG downloaded');
  } finally {
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  }
}
