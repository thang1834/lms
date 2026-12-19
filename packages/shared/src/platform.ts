/**
 * Platform abstraction shared by the web, desktop and mobile shells
 * (ADR-0009 section 4). Business code asks this module which surface it
 * runs on and which native capabilities are actually wired; it must not
 * scatter Tauri or user-agent checks through the UI.
 *
 * Spike status (issue #14/#15): detection and the token-storage contract
 * exist, but no native plugin is wired yet. Every capability therefore
 * reports `false` until its plugin lands and is verified on a real
 * device; flipping a flag here without that verification would let the
 * UI promise behaviour the shell cannot deliver.
 */

export type PlatformKind = "web" | "desktop" | "mobile";

export interface PlatformEnvironment {
  /** True when the Tauri runtime injected its internals into the page. */
  hasTauriInternals: boolean;
  /** Browser/webview user agent, used only to split desktop vs mobile. */
  userAgent: string;
}

export interface PlatformCapabilities {
  /** OS-level notifications (desktop tray / mobile push tray). */
  systemNotifications: boolean;
  /** Remote push through FCM/APNs; needs a provider decision first. */
  pushNotifications: boolean;
  /** Camera QR scanning for attendance. */
  cameraQr: boolean;
  /** Microphone voice-note recording. */
  voiceRecording: boolean;
  /** Refresh token in the OS keychain/keystore (ADR-0009 section 5). */
  secureTokenStorage: boolean;
  /** Signed auto-update channel (desktop updater / store update). */
  autoUpdate: boolean;
}

const MOBILE_USER_AGENT = /Android|iPhone|iPad|iPod/i;

/** Pure detection so every shell and test resolves the same answer. */
export function detectPlatform(environment: PlatformEnvironment): PlatformKind {
  if (!environment.hasTauriInternals) return "web";
  return MOBILE_USER_AGENT.test(environment.userAgent) ? "mobile" : "desktop";
}

/** Reads the current runtime; safe during SSR (reports `web`). */
export function currentPlatform(): PlatformKind {
  if (typeof window === "undefined") return "web";
  return detectPlatform({
    hasTauriInternals: "__TAURI_INTERNALS__" in window,
    userAgent: window.navigator.userAgent,
  });
}

/**
 * Capabilities that are wired and verified today. The web surface keeps
 * its existing browser behaviour; the Tauri shells are a structural
 * spike, so their native capabilities stay off until each plugin slice
 * (notifications, QR, recording, keychain, updater) is verified.
 */
export function capabilitiesFor(kind: PlatformKind): PlatformCapabilities {
  void kind;
  return {
    systemNotifications: false,
    pushNotifications: false,
    cameraQr: false,
    voiceRecording: false,
    secureTokenStorage: false,
    autoUpdate: false,
  };
}

/** Vietnamese label for the shell, shown in the portal sidebar. */
export function platformLabelVi(kind: PlatformKind): string {
  switch (kind) {
    case "desktop":
      return "Ứng dụng máy tính";
    case "mobile":
      return "Ứng dụng điện thoại";
    default:
      return "Bản web";
  }
}

/**
 * Refresh-token storage contract. Desktop/mobile must back this with the
 * OS keychain/keystore and must never fall back to `localStorage`
 * (ADR-0009 section 5); the web shell keeps its existing tab-scoped
 * `sessionStorage` behaviour until the HttpOnly-cookie flow lands.
 */
export interface TokenStorage {
  getRefreshToken(): Promise<string | null>;
  setRefreshToken(token: string): Promise<void>;
  clearRefreshToken(): Promise<void>;
}

/**
 * In-memory storage for the spike and for tests. It deliberately does
 * not persist: a shell restart signs the user out instead of leaving a
 * refresh token in webview storage while the keychain plugin is absent.
 */
export function createMemoryTokenStorage(): TokenStorage {
  let refreshToken: string | null = null;
  return {
    getRefreshToken: () => Promise.resolve(refreshToken),
    setRefreshToken: (token: string) => {
      refreshToken = token;
      return Promise.resolve();
    },
    clearRefreshToken: () => {
      refreshToken = null;
      return Promise.resolve();
    },
  };
}

/**
 * Removes trailing slashes without a regular expression, so a
 * hostile or accidental run of slashes cannot trigger
 * polynomial backtracking (ReDoS) on the configured URL.
 */
function stripTrailingSlashes(value: string): string {
  let end = value.length;
  while (end > 0 && value[end - 1] === "/") {
    end -= 1;
  }
  return value.slice(0, end);
}

/**
 * Resolves the API base URL for a shell. A configured URL always wins.
 * The localhost fallback is a development convenience for web/desktop
 * only: on a phone `localhost` is the phone itself, so mobile returns
 * an empty string to force an explicit LAN/production API address
 * instead of silently calling the wrong host.
 */
export function resolveApiBaseUrl(
  configured: string | null | undefined,
  kind: PlatformKind,
): string {
  const trimmed = stripTrailingSlashes((configured ?? "").trim());
  if (trimmed) return trimmed;
  return kind === "mobile" ? "" : "http://localhost:8080";
}
