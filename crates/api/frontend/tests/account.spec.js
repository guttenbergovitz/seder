import { expect, test } from '@playwright/test';

test('separates My account from Users & access with drawers and shared UI primitives', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();

  // 1. My account: profile, password section, and personal API token lifecycle.
  await page.locator('.sidebar-footer').getByRole('link', { name: 'My account' }).click();
  await expect(page).toHaveURL(/\/admin\/account$/);
  await expect(page.getByRole('heading', { name: 'My account' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Profile' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Password & security' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Personal API tokens' })).toBeVisible();

  const tokenLabel = `CI-${Date.now()}`;
  await expect(page.getByLabel('Rights')).toHaveValue('viewer');
  await expect(page.getByLabel('Expires')).toHaveValue('90');
  await expect(page.getByLabel('Expiry date')).toBeHidden();
  await page.getByLabel('Expires').selectOption('On a chosen date');
  await expect(page.getByLabel('Expiry date')).toBeVisible();
  const nextWeek = new Date(Date.now() + 7 * 86_400_000).toISOString().slice(0, 10);
  await page.getByLabel('Expiry date').fill(nextWeek);
  await page.getByLabel('Token label').fill(tokenLabel);
  await page.getByRole('button', { name: 'Create token' }).click();
  await expect(page.locator('.ui-secret-banner')).toBeVisible();
  await expect(page.locator('.ui-secret-banner [data-copy-value]')).toBeVisible();
  const tokenRow = page.locator('.ui-table tbody tr', { hasText: tokenLabel });
  await expect(tokenRow).toContainText('Viewer');
  await expect(tokenRow).toContainText('Expires soon');

  await page.goto('/admin/dashboard');
  await expect(page.getByRole('alert').filter({ hasText: tokenLabel })).toBeVisible();

  // 2. Users & access: directory + Add user drawer + Manage user drawer.
  await page.locator('[data-nav-group=settings]').getByRole('link', { name: 'Users & access' }).click();
  await expect(page).toHaveURL(/\/admin\/settings\/users$/);
  await expect(page.getByRole('heading', { name: 'Users & access' })).toBeVisible();
  await expect(page.locator('.ui-stat-grid .ui-stat')).toHaveCount(4);

  // An administrator sees and revokes the tokens of an account in its drawer.
  await page.locator('.ui-table tbody tr', { hasText: 'You' }).getByRole('button', { name: 'Manage' }).click();
  const ownDrawer = page.locator('dialog[open]');
  page.once('dialog', dialog => dialog.accept());
  await ownDrawer.getByRole('button', { name: `Revoke ${tokenLabel}` }).click();
  await expect(page).toHaveURL(/\/admin\/settings\/users$/);
  await expect(page.getByRole('button', { name: `Revoke ${tokenLabel}`, includeHidden: true })).toHaveCount(0);
  await page.goto('/admin/settings/audit?action=revoke_api_token');
  await expect(page.locator('main')).toContainText(tokenLabel);
  await page.goto('/admin/settings/users');

  const newUsername = `writer-${Date.now()}`;
  await page.getByRole('button', { name: 'Add user' }).click();
  const addDrawer = page.locator('#add-user-drawer');
  await expect(addDrawer).toBeVisible();
  await addDrawer.getByLabel('Username').fill(newUsername);
  await addDrawer.getByLabel('Initial password').fill('secure-pass-123');
  await addDrawer.getByRole('button', { name: 'Create user' }).click();

  await expect(page).toHaveURL(/\/admin\/settings\/users$/);
  const userRow = page.locator('.ui-table tbody tr', { hasText: newUsername });
  await expect(userRow).toBeVisible();
  await userRow.getByRole('button', { name: 'Manage' }).click();
  const manageDrawer = page.locator('dialog[open]', { hasText: `Manage ${newUsername}` });
  await expect(manageDrawer).toBeVisible();
  await expect(manageDrawer.getByRole('button', { name: 'Save changes' })).toBeVisible();
  await expect(manageDrawer.getByRole('button', { name: 'Reset password' })).toBeVisible();
  await manageDrawer.getByRole('button', { name: 'Close' }).click();
  await expect(manageDrawer).toBeHidden();

  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
