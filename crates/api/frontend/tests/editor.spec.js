import { expect, test } from '@playwright/test';

test.beforeEach(async ({ page }) => {
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page).toHaveURL(/\/admin\/dashboard$/);
  await page.goto('/admin/articles/new');
});

test('saves nested rich text and previews the saved draft before publishing', async ({ page }) => {
  const title = page.getByLabel('Title');
  await title.fill('Harbour notes');
  const blocks = page.locator('[data-field-name=body_blocks]');
  const addBlock = blocks.getByRole('button', { name: 'Add block' });
  await addBlock.click();
  await addBlock.click();

  const body = page.getByRole('textbox', { name: /^body$/i });
  const notes = blocks.getByRole('textbox', { name: /^notes$/i });
  await expect(notes).toHaveCount(2);
  await expect(notes.first()).toHaveAttribute('contenteditable', 'true');
  await expect(notes.last()).toHaveAttribute('contenteditable', 'true');
  await body.fill('Zażółć <gęślą>');
  await notes.first().fill('First nested note');
  await notes.last().fill('Second nested note');

  const publishing = page.getByRole('complementary', { name: 'Publishing' });
  await expect(page.getByRole('button', { name: 'Save draft' })).toHaveCount(1);
  await title.press('Enter');
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  await expect(publishing.getByText('Draft', { exact: true })).toBeVisible();
  await expect(notes.first()).toHaveText('First nested note');
  await expect(notes.last()).toHaveText('Second nested note');

  await page.getByRole('button', { name: 'Preview', exact: true }).click();
  const preview = page.getByRole('dialog', { name: 'Draft preview' });
  await expect(preview.getByText('API response', { exact: true })).toBeVisible();
  const [draftPage] = await Promise.all([
    page.waitForEvent('popup'),
    preview.getByRole('link', { name: 'Open draft page (new tab)' }).click(),
  ]);
  await expect(draftPage.locator('article p').first()).toHaveText('Zażółć <gęślą>');
  await draftPage.close();
  await preview.getByRole('button', { name: 'Close preview' }).click();

  const recordId = new URL(page.url()).pathname.split('/')[3];
  expect((await page.request.get(`/articles/${recordId}`)).status()).toBe(404);

  await publishing.getByRole('button', { name: 'Publish now' }).click();
  await expect(publishing.getByText('Published', { exact: true })).toBeVisible();
  await page.goto(`/articles/${recordId}`);
  await expect(page.getByRole('heading', { name: 'Harbour notes' })).toBeVisible();
  await expect(page.locator('article p').first()).toHaveText('Zażółć <gęślą>');
});

test('clears obsolete reference results while the next query is pending', async ({ page }) => {
  const { promise: nextQueryStarted, resolve: markStarted } = Promise.withResolvers();
  const { promise: nextQueryResponse, resolve: respond } = Promise.withResolvers();
  await page.route('**/admin/articles/options?*', async route => {
    const query = new URL(route.request().url()).searchParams.get('q');
    if (query === 'fresh') {
      markStarted();
      await nextQueryResponse;
      await route.fulfill({ json: [{ id: 'fresh-record', label: 'Fresh result' }] });
    } else {
      await route.fulfill({ json: [{ id: 'old-record', label: 'Old result' }] });
    }
  });

  const picker = page.locator('[data-reference-picker]');
  const search = picker.getByRole('combobox');
  await search.focus();
  await expect(picker.getByRole('option', { name: /Old result/ })).toBeVisible();
  await search.fill('fresh');

  try {
    await nextQueryStarted;
    await expect(picker.getByText('Searching…', { exact: true })).toBeVisible();
    await expect(picker.getByRole('option', { name: /Old result/ })).toHaveCount(0);
    await search.press('Enter');
    await expect(picker.locator('[data-reference-value]')).toHaveValue('');
    await expect(page).toHaveURL(/\/admin\/articles\/new$/);
  } finally {
    respond();
  }

  await expect(picker.getByRole('option', { name: /Fresh result/ })).toBeVisible();
  await search.press('Enter');
  await expect(picker.locator('[data-reference-value]')).toHaveValue('fresh-record');
});
