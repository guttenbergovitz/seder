import { expect, test } from '@playwright/test';

test('public form submission appears in Admin Forms Inbox, opens drawer, marks read, and exports CSV', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const uniqueName = `InboxSender-${Date.now()}`;
  const submit = await page.request.post('/api/v1/forms/contact/submissions', {
    headers: { 'x-forwarded-for': `203.0.113.${Math.floor(Math.random() * 200) + 10}` },
    data: {
      data: {
        name: uniqueName,
        email: 'sender@example.com',
        message: 'Testing custom YAML forms and inbox.',
      },
    },
  });
  expect(submit.status()).toBe(201);

  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();

  await page.locator('[data-nav-group=forms]').getByRole('link', { name: 'Contact form' }).click();
  await expect(page).toHaveURL(/\/admin\/forms\/contact$/);
  await expect(page.getByRole('heading', { name: 'Contact form' })).toBeVisible();
  await expect(page.locator('.ui-stat-grid .ui-stat')).toHaveCount(4);

  const row = page.locator('.ui-table tbody tr', { hasText: uniqueName });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Unread');
  await row.getByRole('button', { name: 'View' }).click();

  const drawer = page.locator('dialog[open]', { hasText: uniqueName });
  await expect(drawer).toBeVisible();
  await expect(drawer).toContainText('Testing custom YAML forms and inbox.');
  await drawer.getByRole('button', { name: 'Mark as read' }).click();

  await expect(page).toHaveURL(/\/admin\/forms\/contact$/);
  await expect(page.locator('.ui-table tbody tr', { hasText: uniqueName })).toContainText('Read');

  const csv = await page.request.get('/admin/forms/contact/export.csv');
  expect(csv.ok()).toBe(true);
  const csvText = await csv.text();
  expect(csvText).toContain('id,status,submitted_at,name,email,message');
  expect(csvText).toContain(uniqueName);

  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
