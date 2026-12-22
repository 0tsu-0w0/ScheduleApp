// Polling that pauses while the window is hidden (minimized, or closed behind the overlay
// panel) and catches up as soon as it is shown again.
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';

// WebView2 keeps reporting the page as visible while its window is minimized or hidden, so
// the main window's state comes from the backend (`report_shown` in src-tauri/src/panel.rs).
let windowShown = true;
const pollers = new Set<() => void>();

function setWindowShown(shown: boolean) {
  if (shown === windowShown) return;
  windowShown = shown;
  for (const sync of pollers) sync();
}

/** Starts following the main window's state. Call once, at startup. */
export async function initWindowShown() {
  if (!('__TAURI_INTERNALS__' in window)) return;
  const w = getCurrentWindow();
  if (w.label !== 'main') return;
  await listen<boolean>('nora://window-shown', (e) => setWindowShown(e.payload));
  // The browser preview's mock answers neither, so only a real "no" counts as hidden.
  setWindowShown((await w.isVisible()) !== false && !(await w.isMinimized()));
}

/** Calls `fn` now and every `ms` while the window is shown. Returns a stop function. */
export function pollWhileVisible(fn: () => void, ms: number): () => void {
  let timer: ReturnType<typeof setInterval> | undefined;
  const sync = () => {
    clearInterval(timer);
    timer = undefined;
    if (!windowShown || document.visibilityState === 'hidden') return;
    fn();
    timer = setInterval(fn, ms);
  };
  sync();
  pollers.add(sync);
  document.addEventListener('visibilitychange', sync);
  return () => {
    clearInterval(timer);
    pollers.delete(sync);
    document.removeEventListener('visibilitychange', sync);
  };
}
