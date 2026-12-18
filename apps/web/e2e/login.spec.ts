import { expect, test } from '@playwright/test';

// Smoke coverage for the center sign-in page (`/{centerSlug}/login`).
// No real backend or database is involved: the only API call the page
// makes is mocked with `page.route`.
const LOGIN_PATH = '/trung-tam-mau/login';

test.describe('center login page', () => {
  test('renders the sign-in form', async ({ page }) => {
    await page.goto(LOGIN_PATH);

    await expect(page.getByRole('heading', { name: 'Đăng nhập' })).toBeVisible();
    await expect(page.getByPlaceholder('ban@trungtam.vn')).toBeVisible();
    await expect(page.getByLabel('Mật khẩu')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Đăng nhập' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Quên mật khẩu?' })).toBeVisible();
  });

  test('serves the phase 9 security headers', async ({ page }) => {
    const response = await page.goto(LOGIN_PATH);
    expect(response).not.toBeNull();

    const headers = response!.headers();
    expect(headers['x-content-type-options']).toBe('nosniff');
    expect(headers['x-frame-options']).toBe('DENY');
    expect(headers['referrer-policy']).toBe('strict-origin-when-cross-origin');
    expect(headers['content-security-policy']).toContain("frame-ancestors 'none'");
  });

  test('navigates to forgot-password keeping the center slug', async ({ page }) => {
    await page.goto(LOGIN_PATH);

    await page.getByRole('link', { name: 'Quên mật khẩu?' }).click();

    await expect(page).toHaveURL(/\/trung-tam-mau\/forgot-password$/);
    await expect(page.getByRole('heading', { name: 'Quên mật khẩu' })).toBeVisible();
  });

  test('blocks submit with empty fields and shows field errors', async ({ page }) => {
    let loginRequests = 0;
    await page.route('**/api/v1/auth/login', async (route) => {
      loginRequests += 1;
      await route.abort();
    });

    await page.goto(LOGIN_PATH);
    await page.getByRole('button', { name: 'Đăng nhập' }).click();

    // Client validation (VeeValidate + Zod) must stop the submit before
    // any API call and surface the per-field messages.
    await expect(page.getByText('Nhập email.')).toBeVisible();
    await expect(page.getByText('Nhập mật khẩu.')).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`${LOGIN_PATH}$`));
    expect(loginRequests).toBe(0);
  });

  test('blocks submit when only the password is missing', async ({ page }) => {
    let loginRequests = 0;
    await page.route('**/api/v1/auth/login', async (route) => {
      loginRequests += 1;
      await route.abort();
    });

    await page.goto(LOGIN_PATH);
    await page.getByPlaceholder('ban@trungtam.vn').fill('hoc-vien@trungtam.vn');
    await page.getByRole('button', { name: 'Đăng nhập' }).click();

    await expect(page.getByText('Nhập mật khẩu.')).toBeVisible();
    await expect(page.getByText('Nhập email.')).toHaveCount(0);
    expect(loginRequests).toBe(0);
  });

  test('shows the invalid-credentials error from a mocked API', async ({ page }) => {
    let requestBody: Record<string, unknown> | null = null;
    await page.route('**/api/v1/auth/login', async (route) => {
      const request = route.request();
      // The API base URL is cross-origin, so answer the CORS preflight
      // the same way the real backend would.
      if (request.method() === 'OPTIONS') {
        await route.fulfill({
          status: 204,
          headers: {
            'access-control-allow-origin': '*',
            'access-control-allow-methods': 'POST, OPTIONS',
            'access-control-allow-headers': 'content-type, authorization',
          },
        });
        return;
      }
      requestBody = request.postDataJSON() as Record<string, unknown>;
      await route.fulfill({
        status: 401,
        contentType: 'application/json',
        headers: { 'access-control-allow-origin': '*' },
        body: JSON.stringify({
          data: null,
          error: {
            code: 'INVALID_CREDENTIALS',
            message: 'Email or password is incorrect.',
          },
        }),
      });
    });

    await page.goto(LOGIN_PATH);
    await page.getByPlaceholder('ban@trungtam.vn').fill('hoc-vien@trungtam.vn');
    await page.getByLabel('Mật khẩu').fill('sai-mat-khau-123');
    await page.getByRole('button', { name: 'Đăng nhập' }).click();

    await expect(page.getByText('Email hoặc mật khẩu không đúng.')).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`${LOGIN_PATH}$`));
    expect(requestBody).toMatchObject({
      email: 'hoc-vien@trungtam.vn',
      centerSlug: 'trung-tam-mau',
    });
  });
});
