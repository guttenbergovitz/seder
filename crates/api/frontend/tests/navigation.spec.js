import { expect, test } from '@playwright/test';

for (const [theme, width] of [['light', 1440], ['dark', 390]]) {
  test(`collapses navigation layers in the ${theme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/admin/login');
    await page.getByLabel('Username').fill('editor');
    await page.getByLabel('Password').fill('local-browser-test');
    await page.getByRole('button', { name: 'Sign in' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

    const nav = page.locator('.admin-navigation');
    const content = nav.locator('[data-nav-group=content]');
    const settings = nav.locator('[data-nav-group=settings]');
    await expect(content.getByRole('link', { name: 'Articles' })).toBeVisible();
    await content.locator('summary').focus();
    await page.keyboard.press('Enter');
    await expect(content).not.toHaveAttribute('open');
    await page.reload();
    await expect(content).not.toHaveAttribute('open');

    await settings.locator('summary').click();
    await expect(settings).not.toHaveAttribute('open');
    await settings.locator('summary').click();
    await settings.getByRole('link', { name: 'Content schema' }).click();
    await expect(settings).toHaveAttribute('open');
    await expect(settings.getByRole('link', { name: 'Content schema' })).toHaveAttribute('aria-current', 'page');
    await expect(content).not.toHaveAttribute('open');

    if (width < 800) {
      await nav.locator(':scope > summary').click();
      await expect(nav).not.toHaveAttribute('open');
      await nav.locator(':scope > summary').click();
      await expect(settings.getByRole('link', { name: 'Content schema' })).toBeVisible();
    }
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  });
}

test('content navigation opens a record layer and returns to the type list', async ({ page }) => {
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();
  const token = 'local-browser-graphql';
  const create = async title => {
    const response = await page.request.post('/graphql', {
      headers: { authorization: `Bearer ${token}` },
      data: { query: `mutation { createDocument(type:"articles", data:{title:"${title}"}) { id } }` },
    });
    const body = await response.json();
    expect(body.errors).toBeUndefined();
  };
  await create('Navigation record one');
  await create('Navigation record two');
  const content = page.locator('[data-nav-group=content]');
  await content.getByRole('link', { name: 'Articles' }).click();
  const layer = page.locator('[data-nav-layer=records]');
  await expect(layer).toBeVisible();
  await expect(layer.locator('header')).toContainText('Articles');
  const record = layer.locator('a.nav-record').first();
  await expect(record).toBeVisible();
  const recordId = new URL(await record.getAttribute('href'), page.url()).pathname.split('/').filter(Boolean).at(-2);
  await record.click();
  await expect(page).toHaveURL(new RegExp(`/admin/records/${recordId}/edit$`));
  await expect(page.locator('[data-nav-layer=records] a[aria-current=page]')).toBeVisible();
  await page.locator('[data-nav-layer=records] [data-nav-back]').click();
  await expect(page.locator('[data-nav-layer=records]')).toBeHidden();
  await expect(page.locator('[data-nav-group=content]')).toBeVisible();
});

test('navigation disclosures work without JavaScript', async ({ browser, baseURL }) => {
  const context = await browser.newContext({ baseURL, javaScriptEnabled: false });
  try {
    const page = await context.newPage();
    await page.goto('/admin/login');
    await page.getByLabel('Username').fill('editor');
    await page.getByLabel('Password').fill('local-browser-test');
    await page.getByRole('button', { name: 'Sign in' }).click();
    const group = page.locator('[data-nav-group=content]');
    await expect(group.getByRole('link', { name: 'Articles' })).toBeVisible();
    await group.locator('summary').focus();
    await page.keyboard.press('Enter');
    await expect(group).not.toHaveAttribute('open');
    await page.keyboard.press('Enter');
    await expect(group.getByRole('link', { name: 'Articles' })).toBeVisible();
  } finally {
    await context.close();
  }
});
