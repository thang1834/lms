import { defineStore } from 'pinia';
import { ApiClient, type TokenResponse, type UserProfile } from '@lms/api-client';

/**
 * Session, current center and roles (frontend-requirements.md section
 * 17: Pinia owns session/center/permissions, server data stays in
 * fetch composables).
 *
 * Token storage: the access token lives in memory only. The backend
 * does not set an HttpOnly refresh cookie yet, so the refresh token is
 * kept in `sessionStorage` (tab-scoped, cleared when the tab closes,
 * never `localStorage`). When the backend gains an HttpOnly cookie
 * refresh flow, drop the sessionStorage copy and rely on the cookie.
 */
const REFRESH_KEY = 'lms.refreshToken';
const CENTER_SLUG_KEY = 'lms.centerSlug';

interface AuthState {
  accessToken: string | null;
  user: UserProfile | null;
  centerSlug: string | null;
  restored: boolean;
}

// Kept outside Pinia state: a class instance must not become reactive.
let sharedClient: ApiClient | null = null;

export const useAuthStore = defineStore('auth', {
  state: (): AuthState => ({
    accessToken: null,
    user: null,
    centerSlug: null,
    restored: false,
  }),
  getters: {
    isSignedIn: (state) => state.user !== null && state.accessToken !== null,
    roles: (state) => state.user?.roles ?? [],
  },
  actions: {
    api(): ApiClient {
      if (!sharedClient) {
        const config = useRuntimeConfig();
        sharedClient = new ApiClient({
          baseUrl: config.public.apiBaseUrl as string,
          getAccessToken: () => this.accessToken,
          refreshSession: () => this.refresh(),
        });
      }
      return sharedClient;
    },

    rememberCenterSlug(slug: string | null) {
      this.centerSlug = slug;
      if (import.meta.client) {
        if (slug) sessionStorage.setItem(CENTER_SLUG_KEY, slug);
        else sessionStorage.removeItem(CENTER_SLUG_KEY);
      }
    },

    applyTokens(tokens: TokenResponse) {
      this.accessToken = tokens.accessToken;
      this.user = tokens.user;
      if (import.meta.client) sessionStorage.setItem(REFRESH_KEY, tokens.refreshToken);
    },

    clearSession() {
      this.accessToken = null;
      this.user = null;
      if (import.meta.client) sessionStorage.removeItem(REFRESH_KEY);
    },

    /** Restore the session once per page load from the stored refresh token. */
    async restore(): Promise<void> {
      if (this.restored || !import.meta.client) return;
      this.restored = true;
      this.centerSlug = sessionStorage.getItem(CENTER_SLUG_KEY);
      if (!this.isSignedIn && sessionStorage.getItem(REFRESH_KEY)) {
        await this.refresh();
      }
    },

    async refresh(): Promise<boolean> {
      if (!import.meta.client) return false;
      const refreshToken = sessionStorage.getItem(REFRESH_KEY);
      if (!refreshToken) return false;
      try {
        const tokens = await this.api().post<TokenResponse>('/api/v1/auth/refresh', {
          refreshToken,
        });
        this.applyTokens(tokens);
        return true;
      } catch {
        this.clearSession();
        return false;
      }
    },

    async login(
      email: string,
      password: string,
      centerSlug: string | null,
      captcha?: { challengeId: string; answer: string } | null,
    ) {
      this.rememberCenterSlug(centerSlug);
      const tokens = await this.api().post<TokenResponse>('/api/v1/auth/login', {
        email,
        password,
        deviceType: 'pc',
        centerSlug: centerSlug ?? undefined,
        // Feature 102: only sent after CAPTCHA_REQUIRED.
        captchaChallengeId: captcha?.challengeId,
        captchaAnswer: captcha?.answer,
      });
      this.applyTokens(tokens);
      return tokens.user;
    },

    async verifyTwoFactor(challengeToken: string, code: string) {
      const tokens = await this.api().post<TokenResponse>('/api/v1/auth/two-factor/verify', {
        challengeToken,
        code,
      });
      this.applyTokens(tokens);
      return tokens.user;
    },

    async fetchMe(): Promise<UserProfile> {
      const user = await this.api().get<UserProfile>('/api/v1/auth/me');
      this.user = user;
      return user;
    },

    async logout() {
      try {
        await this.api().post('/api/v1/auth/logout');
      } catch {
        // The local session is dropped either way; the server session
        // expires on its own if the revoke call never landed.
      }
      this.clearSession();
    },
  },
});
