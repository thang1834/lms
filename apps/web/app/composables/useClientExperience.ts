import type { ClientPreferences } from '@lms/api-client';

/**
 * Locale and accessibility preferences (feature 80).
 *
 * The backend preference row is the source of truth;
 * this composable applies it to the document
 * (language, text scale, reduced motion, high
 * contrast) and mirrors it to local storage so the
 * shell renders correctly before the API answers.
 * Only preference values are mirrored, never tenant
 * data. The message catalog covers the app shell;
 * translating every screen is follow-up work, so
 * untranslated screens stay Vietnamese.
 */
export type ClientLocale = 'vi' | 'en';

const STORAGE_KEY = 'lms-client-preferences';

const MESSAGES: Record<ClientLocale, Record<string, string>> = {
  vi: {
    skipToContent: 'Bỏ qua tới nội dung chính',
    mainNavigation: 'Điều hướng chính',
    greeting: 'Xin chào',
    signOut: 'Đăng xuất',
    toggleTheme: 'Đổi giao diện sáng/tối',
    offline: 'Bạn đang ngoại tuyến. Thay đổi sẽ được đồng bộ khi có mạng.',
    online: 'Đã có mạng trở lại.',
    clientExperience: 'Ngoại tuyến · Ngôn ngữ · Trợ năng',
  },
  en: {
    skipToContent: 'Skip to main content',
    mainNavigation: 'Main navigation',
    greeting: 'Hello',
    signOut: 'Sign out',
    toggleTheme: 'Toggle light/dark theme',
    offline: 'You are offline. Changes will sync when you reconnect.',
    online: 'Back online.',
    clientExperience: 'Offline · Language · Accessibility',
  },
};

export interface AppliedPreferences {
  locale: ClientLocale;
  textScalePercent: number;
  reducedMotion: boolean;
  highContrast: boolean;
  offlineEnabled: boolean;
}

const DEFAULTS: AppliedPreferences = {
  locale: 'vi',
  textScalePercent: 100,
  reducedMotion: false,
  highContrast: false,
  offlineEnabled: true,
};

const state = reactive<AppliedPreferences>({ ...DEFAULTS });
const isOnline = ref(true);
let listenersBound = false;

function applyToDocument() {
  if (!import.meta.client) return;
  const root = document.documentElement;
  root.lang = state.locale;
  root.style.fontSize = `${state.textScalePercent}%`;
  root.classList.toggle('lms-reduced-motion', state.reducedMotion);
  root.classList.toggle('lms-high-contrast', state.highContrast);
}

function persist() {
  if (!import.meta.client) return;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
  } catch {
    // Private mode or a full store: preferences
    // still apply for this session.
  }
}

function restore() {
  if (!import.meta.client) return;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as Partial<AppliedPreferences>;
    if (parsed.locale === 'vi' || parsed.locale === 'en') state.locale = parsed.locale;
    if ([90, 100, 110, 125, 150].includes(parsed.textScalePercent ?? 0)) {
      state.textScalePercent = parsed.textScalePercent as number;
    }
    state.reducedMotion = parsed.reducedMotion === true;
    state.highContrast = parsed.highContrast === true;
    state.offlineEnabled = parsed.offlineEnabled !== false;
  } catch {
    // A corrupt mirror falls back to defaults.
  }
}

export function useClientExperience() {
  if (import.meta.client && !listenersBound) {
    listenersBound = true;
    restore();
    isOnline.value = navigator.onLine;
    window.addEventListener('online', () => (isOnline.value = true));
    window.addEventListener('offline', () => (isOnline.value = false));
    applyToDocument();
  }

  function t(key: string): string {
    return MESSAGES[state.locale][key] ?? MESSAGES.vi[key] ?? key;
  }

  function apply(preferences: ClientPreferences) {
    state.locale = preferences.locale === 'en' ? 'en' : 'vi';
    state.textScalePercent = preferences.textScalePercent;
    state.reducedMotion = preferences.reducedMotion;
    state.highContrast = preferences.highContrast;
    state.offlineEnabled = preferences.offlineEnabled;
    applyToDocument();
    persist();
  }

  return { preferences: state, isOnline, t, apply };
}
