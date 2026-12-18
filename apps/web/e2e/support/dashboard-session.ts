import type { Page, Route } from '@playwright/test';

/**
 * Shared mocks that sign a dashboard page in without a real backend.
 *
 * The web app keeps the refresh token in `sessionStorage`
 * (`lms.refreshToken`, see `app/stores/auth.ts`) and restores the
 * session on the first navigation by posting it to
 * `/api/v1/auth/refresh`; the route guard then lets `/dashboard/**`
 * render instead of redirecting to the center login page. Seeding
 * that token and mocking the refresh response is therefore the whole
 * sign-in. The portal shell also starts the notification badge
 * (unread-count poll + WebSocket ticket), so those endpoints are
 * mocked too; otherwise every dashboard spec would leak real
 * requests to the API base URL and retry in the background.
 *
 * Specs still mock their own page endpoints with `page.route` and
 * should answer them through {@link fulfillApiJson} so the envelope
 * and CORS behaviour match the real backend.
 */

const CORS_HEADERS = {
  'access-control-allow-origin': '*',
  'access-control-allow-methods': 'GET, POST, PUT, DELETE, OPTIONS',
  'access-control-allow-headers': 'content-type, authorization',
};

/**
 * Answers one API request the way the backend does: the
 * `{ data, error, meta? }` envelope as JSON, plus the CORS preflight
 * (the API base URL is cross-origin to the preview server, and the
 * bearer header makes every call preflighted). Callers that count
 * requests must ignore `OPTIONS` themselves before calling this.
 */
export async function fulfillApiJson(
  route: Route,
  data: unknown,
  options: { status?: number; meta?: unknown } = {},
): Promise<void> {
  if (route.request().method() === 'OPTIONS') {
    await route.fulfill({ status: 204, headers: CORS_HEADERS });
    return;
  }
  await route.fulfill({
    status: options.status ?? 200,
    contentType: 'application/json',
    headers: CORS_HEADERS,
    body: JSON.stringify({ data, error: null, meta: options.meta }),
  });
}

/** Empty first page in the shape `ApiClient.getPage` unwraps. */
export function emptyPageMeta(perPage = 20) {
  return { page: 1, perPage, total: 0, totalPages: 0 };
}

export interface MockDashboardSessionOptions {
  /** Roles on the mocked profile; defaults to a center super admin. */
  roles?: string[];
  centerSlug?: string;
}

/**
 * Signs the page in as a center user (super admin by default, so
 * manage actions render) and silences the notification shell.
 * Call before `page.goto` so the seeded refresh token is present
 * when the route guard restores the session.
 */
export async function mockDashboardSession(
  page: Page,
  options: MockDashboardSessionOptions = {},
): Promise<void> {
  const roles = options.roles ?? ['SUPER_ADMIN'];
  const centerSlug = options.centerSlug ?? 'trung-tam-mau';

  await page.addInitScript((slug: string) => {
    try {
      sessionStorage.setItem('lms.refreshToken', 'e2e-refresh-token');
      sessionStorage.setItem('lms.centerSlug', slug);
    } catch {
      // Storage can be unavailable on the initial blank page; the
      // script re-runs on the real navigation, where it succeeds.
    }
  }, centerSlug);

  await page.route('**/api/v1/auth/refresh', async (route) => {
    await fulfillApiJson(route, {
      accessToken: 'e2e-access-token',
      refreshToken: 'e2e-refresh-token',
      tokenType: 'Bearer',
      expiresIn: 3600,
      user: {
        id: '00000000-0000-4000-8000-000000000001',
        email: 'quan-tri@trungtam.vn',
        fullName: 'Quản trị E2E',
        centerId: '00000000-0000-4000-8000-000000000002',
        roles,
        mustChangePassword: false,
        twoFactorEnabled: false,
      },
    });
  });

  // Notification shell: unread badge poll and the WebSocket ticket.
  await page.route('**/api/v1/notifications**', async (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname.endsWith('/notifications/ws-ticket')) {
      await fulfillApiJson(route, {
        ticket: 'e2e-ws-ticket',
        expiresInSeconds: 60,
        wsPath: '/api/v1/notifications/ws',
      });
      return;
    }
    await fulfillApiJson(route, [], { meta: emptyPageMeta(1) });
  });
  await page.routeWebSocket('**/api/v1/notifications/ws**', (socket) => {
    socket.send(
      JSON.stringify({
        type: 'connected',
        unreadCount: 0,
        heartbeatSeconds: 30,
        maxConnectionSeconds: 1800,
      }),
    );
  });
}
