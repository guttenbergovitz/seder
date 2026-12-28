import { expect, test } from '@playwright/test';

for (const [theme, width] of [['light', 1440], ['dark', 390]]) {
  test(`a former slug is announced, kept and can be removed in the ${theme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.addInitScript(t => localStorage.setItem('seder-theme', t), theme);
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/admin/login');
    await page.getByLabel('Username').fill('editor');
    await page.getByLabel('Password').fill('local-browser-test');
    await page.getByRole('button', { name: 'Sign in' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

    const note = page.getByText('the current one keeps leading to this record');
    const slug = page.getByLabel('Slug', { exact: true });
    const publish = async () => {
      await page.getByRole('button', { name: /^Publish/ }).first().click();
      await expect(page.locator('[data-editor-notice]')).toContainText('Published');
    };
    await page.goto('/admin/addresses/new');
    await expect(note).toHaveCount(0);
    await page.getByLabel('Title').fill('Prices');
    await slug.fill(`prices-${theme}`);
    await publish();
    await expect(note).toBeVisible();
    await expect(page.getByText('Former slugs')).toHaveCount(0);
    await slug.fill(`price-list-${theme}`);
    await publish();

    const lookup = () => page.request.get(`/api/v1/content/addresses/by-slug/prices-${theme}`);
    const found = await lookup();
    expect(found.url()).toContain(`/by-slug/price-list-${theme}`);
    expect((await found.json()).data.slug).toBe(`price-list-${theme}`);

    const former = page.locator('details', { has: page.getByText('Former slugs') });
    await former.locator('summary').click();
    await expect(former).toContainText(`prices-${theme}`);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    await page.screenshot({ path: `test-results/former-slugs-${theme}.png`, fullPage: true });

    page.on('dialog', dialog => dialog.accept());
    await former.getByRole('button', { name: `Remove former slug prices-${theme}` }).click();
    await expect(page.locator('[data-editor-notice]')).toContainText('Former slug removed.');
    await expect(page.getByText('Former slugs')).toHaveCount(0);
    expect((await lookup()).status()).toBe(404);
    await page.goto('/admin/settings/audit');
    await expect(page.locator('table').getByText('remove_former_slug').first()).toBeVisible();
  });
}
