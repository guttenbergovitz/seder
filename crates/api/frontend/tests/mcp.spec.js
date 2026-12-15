import { expect, test } from '@playwright/test';

test('Settings -> Agent access (MCP) displays mode, toggles policy, and updates exposed tools', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();

  await page.locator('[data-nav-group=settings]').getByRole('link', { name: 'Agent access (MCP)' }).click();
  await expect(page).toHaveURL(/\/admin\/settings\/mcp$/);
  await expect(page.getByRole('heading', { name: 'Agent access (MCP)' })).toBeVisible();
  await expect(page.locator('.ui-stat-grid .ui-stat')).toHaveCount(3);
  await expect(page.locator('.ui-table')).toContainText('validate_document');
  await expect(page.locator('.ui-table')).not.toContainText('create_draft');

  // Switch to Draft authoring and verify write tools appear.
  await page.locator('input[name="mode"][value="draft_write"]').check();
  await page.getByRole('button', { name: 'Save policy' }).click();
  await expect(page.locator('.ui-notice')).toContainText('Draft authoring');
  await expect(page.locator('.ui-table')).toContainText('create_draft');
  await expect(page.locator('.ui-table')).toContainText('update_draft');

  // Switch back to Read & validate only.
  await page.locator('input[name="mode"][value="read_only"]').check();
  await page.getByRole('button', { name: 'Save policy' }).click();
  await expect(page.locator('.ui-notice')).toContainText('Read & validate only');
  await expect(page.locator('.ui-table')).not.toContainText('create_draft');
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
