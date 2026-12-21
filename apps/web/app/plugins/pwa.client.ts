/**
 * Registers the offline shell service worker
 * (feature 80) in production builds only, so the
 * development server never serves a stale shell.
 * The worker caches static shell assets only; see
 * public/sw.js for the boundary. Registration
 * failure (unsupported browser, insecure origin)
 * leaves the app fully usable online.
 */
export default defineNuxtPlugin(() => {
  if (import.meta.dev) return;
  if (!('serviceWorker' in navigator)) return;
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {
      // Offline shell is an enhancement, never a
      // requirement for using the portal.
    });
  });
});
