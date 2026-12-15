import { expect, test } from '@playwright/test';

test('Settings Roles & permissions creates a custom role, sets own/field rules, and enforces them in the editor', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/admin/login');
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();

  await page.goto('/admin/settings/roles');
  await expect(page.getByRole('heading', { name: 'Roles & permissions' })).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

  const slug = `copywriter_${Date.now().toString().slice(-5)}`;
  await page.getByRole('button', { name: 'Add role' }).click();
  const drawer = page.locator('#add-role-drawer');
  await expect(drawer).toBeVisible();
  await drawer.getByLabel('Display name').fill('Copywriter');
  await drawer.getByLabel('Role slug').fill(slug);
  await drawer.getByLabel('Description').fill('Drafts own articles with restricted fields.');
  await drawer.getByRole('button', { name: 'Create role' }).click();

  await expect(page).toHaveURL(new RegExp(`/admin/settings/roles/${slug}\\?notice=created$`));
  const articlesPanel = page.locator('[data-role-type="articles"]');
  await expect(articlesPanel).toBeVisible();
  await articlesPanel.locator('select[name="create_scope"]').selectOption('own');
  await articlesPanel.locator('select[name="read_scope"]').selectOption('own');
  await articlesPanel.locator('select[name="update_scope"]').selectOption('own');
  await articlesPanel.locator('select[name="delete_scope"]').selectOption('none');
  await articlesPanel.locator('select[name="publish_scope"]').selectOption('none');
  await articlesPanel.locator('select[name="field__summary"]').selectOption('readonly');
  await articlesPanel.locator('select[name="field__clip"]').selectOption('hidden');
  await articlesPanel.getByRole('button', { name: 'Save permissions' }).click();

  await expect(page).toHaveURL(new RegExp(`/admin/settings/roles/${slug}\\?notice=saved$`));
  await expect(articlesPanel.locator('select[name="read_scope"]')).toHaveValue('own');
  await expect(articlesPanel.locator('select[name="field__summary"]')).toHaveValue('readonly');
  await expect(articlesPanel.locator('select[name="field__clip"]')).toHaveValue('hidden');

  // Assign a fresh user to the custom role and verify editor field enforcement.
  const username = `writer_${Date.now().toString().slice(-5)}`;
  await page.goto('/admin/settings/users');
  await page.getByRole('button', { name: 'Add user' }).click();
  const userDrawer = page.locator('#add-user-drawer');
  await userDrawer.getByLabel('Username').fill(username);
  await userDrawer.getByLabel('Initial password').fill('copywriter-secret-123');
  await userDrawer.locator(`input[type="radio"][value="${slug}"]`).check();
  await userDrawer.getByRole('button', { name: 'Create user' }).click();
  await expect(page.getByText(username, { exact: true })).toBeVisible();

  // Sign out and sign in as the custom-role user.
  await page.getByRole('button', { name: 'Sign out' }).click();
  await page.getByLabel('Username').fill(username);
  await page.getByLabel('Password').fill('copywriter-secret-123');
  await page.getByRole('button', { name: 'Sign in' }).click();

  await page.goto('/admin/articles/new');
  await expect(page.locator('#editor-form')).toBeVisible();
  // `clip` is hidden for this role; `summary` is rendered read-only without an editable textarea.
  await expect(page.locator('input[name="clip"], textarea[name="clip"]')).toHaveCount(0);
  await expect(page.locator('textarea[name="summary"]')).toHaveCount(0);
  await expect(page.locator('.field-readonly', { hasText: 'Summary' })).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
