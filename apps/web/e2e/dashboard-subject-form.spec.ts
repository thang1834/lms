import { expect, test, type Page } from '@playwright/test';

import {
  emptyPageMeta,
  fulfillApiJson,
  mockDashboardSession,
} from './support/dashboard-session';

// Dashboard form validation beyond the login page (phase 9, issue
// #13): the create-subject form on `/dashboard/subjects` must block
// invalid submits client-side (VeeValidate + Zod via the typed-schema
// adapter fixed in #200) without any create request, and send the
// POST once the input is valid. Session and API are mocked; no real
// backend or database is involved.
const SUBJECTS_PATH = '/dashboard/subjects';

interface SubjectRow {
  id: string;
  centerId: string;
  code: string;
  name: string;
  description: string | null;
  status: string;
  courseCount: number;
  createdAt: string;
  updatedAt: string;
}

/**
 * Mocks the subjects/courses list endpoints the page loads on mount
 * and records every create-subject POST (body + auth header). A
 * created subject is kept in memory so the reload after a successful
 * submit renders it in the table, like the real backend would.
 */
async function mockSubjectsApi(page: Page) {
  const created: SubjectRow[] = [];
  const createRequests: { body: Record<string, unknown>; authorization: string | null }[] = [];

  await page.route('**/api/v1/subjects**', async (route) => {
    const request = route.request();
    if (request.method() === 'POST') {
      const body = request.postDataJSON() as Record<string, unknown>;
      createRequests.push({ body, authorization: request.headers()['authorization'] ?? null });
      const subject: SubjectRow = {
        id: '00000000-0000-4000-8000-000000000010',
        centerId: '00000000-0000-4000-8000-000000000002',
        code: String(body.code),
        name: String(body.name),
        description: (body.description as string | null) ?? null,
        status: String(body.status ?? 'active'),
        courseCount: 0,
        createdAt: '2026-12-18T00:00:00Z',
        updatedAt: '2026-12-18T00:00:00Z',
      };
      created.push(subject);
      await fulfillApiJson(route, subject, { status: 201 });
      return;
    }
    await fulfillApiJson(route, created, {
      meta: { ...emptyPageMeta(), total: created.length, totalPages: created.length ? 1 : 0 },
    });
  });
  await page.route('**/api/v1/courses**', async (route) => {
    await fulfillApiJson(route, [], { meta: emptyPageMeta() });
  });

  return { createRequests };
}

/** Opens the subjects page signed in and reveals the create form. */
async function openCreateSubjectForm(page: Page) {
  await page.goto(SUBJECTS_PATH);
  await expect(page.getByRole('heading', { name: 'Môn học & khoá học' })).toBeVisible();
  await expect(page.getByText('Chưa có môn học nào khớp bộ lọc')).toBeVisible();

  await page.getByRole('button', { name: 'Tạo môn học' }).click();
  const form = page.locator('form');
  await expect(form.getByRole('heading', { name: 'Tạo môn học' })).toBeVisible();
  return form;
}

test.describe('dashboard create-subject form validation', () => {
  test('blocks empty and invalid submits, then posts once corrected', async ({ page }) => {
    await mockDashboardSession(page);
    const { createRequests } = await mockSubjectsApi(page);
    const form = await openCreateSubjectForm(page);
    const submit = form.getByRole('button', { name: 'Tạo môn học' });

    // Empty submit: per-field Vietnamese errors, no create request.
    await submit.click();
    await expect(
      form.getByText('Mã gồm 1-20 ký tự chữ, số, dấu gạch ngang hoặc gạch dưới.'),
    ).toBeVisible();
    await expect(form.getByText('Nhập tên môn học.')).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`${SUBJECTS_PATH}$`));
    expect(createRequests).toHaveLength(0);

    // A code with characters outside the allowed set is still blocked
    // even when the name is valid.
    await form.getByLabel(/Mã môn/).fill('mã sai!');
    await form.getByLabel(/Tên môn/).fill('Toán học');
    await submit.click();
    await expect(
      form.getByText('Mã gồm 1-20 ký tự chữ, số, dấu gạch ngang hoặc gạch dưới.'),
    ).toBeVisible();
    await expect(form.getByText('Nhập tên môn học.')).toHaveCount(0);
    expect(createRequests).toHaveLength(0);

    // Corrected input goes through exactly once, with the session
    // bearer token, and the created subject appears after reload.
    await form.getByLabel(/Mã môn/).fill('TOAN');
    await submit.click();

    // Exact match: the toast also renders an aria-live copy.
    await expect(page.getByText('Đã tạo môn học.', { exact: true })).toBeVisible();
    expect(createRequests).toHaveLength(1);
    expect(createRequests[0]?.body).toMatchObject({
      code: 'TOAN',
      name: 'Toán học',
      status: 'active',
    });
    expect(createRequests[0]?.authorization).toBe('Bearer e2e-access-token');
    await expect(page.getByRole('cell', { name: /Toán học/ })).toBeVisible();
  });

  test('blocks submit when only the subject name is missing', async ({ page }) => {
    await mockDashboardSession(page);
    const { createRequests } = await mockSubjectsApi(page);
    const form = await openCreateSubjectForm(page);

    await form.getByLabel(/Mã môn/).fill('VAN');
    await form.getByRole('button', { name: 'Tạo môn học' }).click();

    await expect(form.getByText('Nhập tên môn học.')).toBeVisible();
    await expect(
      form.getByText('Mã gồm 1-20 ký tự chữ, số, dấu gạch ngang hoặc gạch dưới.'),
    ).toHaveCount(0);
    expect(createRequests).toHaveLength(0);
  });
});
