import { expect, test } from '@playwright/test';

for (const [theme, width] of [['light', 1440], ['dark', 390]]) {
  test(`editorial review panel moves through request and review in the ${theme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.addInitScript(t => localStorage.setItem('seder-theme', t), theme);
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/admin/login');
    await page.getByLabel('Username').fill('editor');
    await page.getByLabel('Password').fill('local-browser-test');
    await page.getByRole('button', { name: 'Sign in' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

    const title = `Review note ${theme} ${Date.now()}`;
    await page.goto('/admin/reviewed_notes/new');
    await page.getByLabel('Title').fill(title);
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit/);

    const panel = page.locator('.publish-review');
    await expect(panel).toContainText('Review needed');
    await panel.screenshot({ path: `test-results/review-${theme}-needed.png` });

    await panel.getByRole('button', { name: 'Request review' }).click();
    await expect(page.locator('[data-editor-notice]')).toContainText('Sent for review.');
    await expect(page.locator('.publish-review')).toContainText('In review');
    // The author of a review request cannot decide it, so neither decision is offered.
    await expect(page.locator('.publish-review').getByRole('button', { name: 'Approve' })).toHaveCount(0);
    await expect(page.locator('.publish-review').getByRole('button', { name: 'Reject' })).toHaveCount(0);
    await page.locator('.publish-review').screenshot({ path: `test-results/review-${theme}-in-review.png` });
  });
}
