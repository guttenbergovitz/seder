import { expect, test } from '@playwright/test';

const TINY_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

test('media library gallery, audit log filters, and Cmd+K command palette work end-to-end', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();

  // 1. Media library: dropzone upload + gallery grid + kind & view filters.
  await page.goto('/admin/media');
  await expect(page.locator('.ui-dropzone')).toBeVisible();
  const stem = `gallery-${Date.now()}`;
  const filename = `${stem}.png`;
  await page.locator('.ui-dropzone input[type="file"]').setInputFiles({
    name: filename,
    mimeType: 'image/png',
    buffer: TINY_PNG,
  });
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  await page.goto('/admin/media');
  await expect(page.locator('.ui-media-grid')).toBeVisible();
  await expect(page.locator('.ui-media-card', { hasText: stem })).toBeVisible();
  await page.getByLabel('Filter by file type').selectOption('files');
  await page.getByRole('button', { name: 'Filter' }).click();
  await expect(page.locator('.ui-media-card', { hasText: stem })).toHaveCount(0);
  await page.getByLabel('Filter by file type').selectOption('images');
  await page.getByLabel('Display mode').selectOption('table');
  await page.getByRole('button', { name: 'Filter' }).click();
  await expect(page.locator('.record-table')).toContainText(stem);

  // 2. Audit log: summary metrics + filter bar.
  await page.goto('/admin/settings/audit');
  await expect(page.getByRole('heading', { name: 'Audit log' })).toBeVisible();
  await expect(page.locator('.ui-stat-grid .ui-stat')).toHaveCount(3);
  await expect(page.locator('.ui-filter-bar')).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

  // 3. Global Command Palette (⌘K / Ctrl+K).
  const uniqueTitle = `CmdKTarget-${Date.now()}`;
  const response = await page.request.post('/graphql', {
    headers: { authorization: 'Bearer local-browser-graphql' },
    data: { query: `mutation { createDocument(type:"articles", data:{title:"${uniqueTitle}"}) { id } }` },
  });
  const body = await response.json();
  expect(body.errors).toBeUndefined();
  const createdId = body.data.createDocument.id;

  await page.locator('[data-command-open]').click();
  const palette = page.locator('#command-palette');
  await expect(palette).toBeVisible();
  const input = palette.locator('[data-command-input]');
  await input.fill(uniqueTitle);
  await expect(palette.locator('.ui-command-item')).toHaveCount(1);
  await expect(palette.locator('.ui-command-item', { hasText: uniqueTitle })).toBeVisible();
  await input.press('Enter');
  await expect(page).toHaveURL(new RegExp(`/admin/records/${createdId}/edit$`));
});
