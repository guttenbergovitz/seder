import { expect, test } from '@playwright/test';

for (const [theme, width] of [['light', 1440], ['dark', 390]]) {
  test(`collapses navigation layers in the ${theme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.addInitScript(t => localStorage.setItem('seder-theme', t), theme);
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

test('records pane filters records, collapses, and editor publishing rail collapses', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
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
    return body.data.createDocument.id;
  };
  const uniqueA = `PaneAlpha-${Date.now()}`;
  const uniqueB = `PaneBeta-${Date.now()}`;
  const idA = await create(uniqueA);
  await create(uniqueB);

  await page.locator('[data-nav-group=content]').getByRole('link', { name: 'Articles' }).click();
  const layer = page.locator('[data-nav-layer=records]');
  await expect(layer).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

  const search = layer.locator('[data-nav-search]');
  await search.fill(uniqueA);
  await expect(layer.locator('a.nav-record')).toHaveCount(1);
  await expect(layer.locator('a.nav-record').first()).toContainText(uniqueA);

  await layer.locator('[data-nav-pane-collapse]').click();
  await expect(layer).toBeHidden();
  const restore = page.locator('[data-nav-pane-expand]');
  await expect(restore).toBeVisible();

  await page.goto(`/admin/records/${idA}/edit`);
  await expect(layer).toBeHidden();
  await expect(restore).toBeVisible();
  await restore.click();
  await expect(layer).toBeVisible();

  const publishPanel = page.locator('#publishing');
  await expect(publishPanel).toBeVisible();
  const railToggle = page.locator('.page-actions [data-rail-toggle]');
  await railToggle.click();
  await expect(publishPanel).toBeHidden();
  await expect(railToggle).toHaveAttribute('aria-expanded', 'false');
  await page.reload();
  await expect(publishPanel).toBeHidden();
  await railToggle.click();
  await expect(publishPanel).toBeVisible();
  await expect(railToggle).toHaveAttribute('aria-expanded', 'true');

  // Verify primary sidebar collapse, restore, and resize, plus zero dashboard panel overflow.
  await page.goto('/admin/dashboard');
  const overflow = await page.evaluate(() =>
    [...document.querySelectorAll('.dashboard-panel')].some(el => el.scrollWidth > el.clientWidth + 1)
  );
  expect(overflow).toBe(false);

  const sidebar = page.locator('.admin-sidebar');
  const initialWidth = (await sidebar.boundingBox()).width;
  expect(initialWidth).toBeGreaterThanOrEqual(275);
  await page.locator('[data-resize-target="sidebar"]').focus();
  await page.keyboard.press('ArrowRight');
  await expect.poll(async () => (await sidebar.boundingBox()).width).toBeGreaterThan(initialWidth);

  await page.locator('[data-sidebar-collapse]').click();
  await expect(sidebar).toBeVisible();
  await expect(sidebar.locator('.brand-mark')).toBeVisible();
  await expect.poll(async () => (await sidebar.boundingBox()).width).toBeLessThanOrEqual(76);
  await expect(page.locator('[data-sidebar-collapse]')).toHaveAttribute('aria-expanded', 'false');

  await sidebar.getByRole('link', { name: 'Overview' }).hover();
  await expect(page.locator('.ui-tooltip')).toBeVisible();
  await expect(page.locator('.ui-tooltip')).toHaveText('Overview');

  await page.reload();
  await expect(sidebar).toBeVisible();
  await expect.poll(async () => (await sidebar.boundingBox()).width).toBeLessThanOrEqual(76);

  await page.locator('[data-sidebar-collapse]').click();
  await expect.poll(async () => (await sidebar.boundingBox()).width).toBeGreaterThanOrEqual(275);
  await expect(page.locator('[data-sidebar-collapse]')).toHaveAttribute('aria-expanded', 'true');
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

test('root welcome page renders cleanly and links into Admin and GraphQL', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'A little order in a world of content.' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Open Admin' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'GraphQL Playground' })).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.getByRole('link', { name: 'Open Admin' }).click();
  await expect(page).toHaveURL(/\/admin\/login$/);
});
