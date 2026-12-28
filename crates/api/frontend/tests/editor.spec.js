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
  const title = page.locator('input[name=title]');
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
  await expect(page.locator('link[rel=canonical]')).toHaveAttribute('href', `/articles/${recordId}`);
  await expect(page.locator('article p').first()).toHaveText('Zażółć <gęślą>');

  await page.goto(`/admin/records/${recordId}/edit`);
  await page.locator('input[name=title]').fill('Unpublished draft edit');
  await publishing.getByRole('button', { name: 'Save draft' }).click();
  await publishing.getByText('Manage publication').click();
  await publishing.getByRole('button', { name: 'Discard changes' }).click();
  await page.getByRole('dialog', { name: 'Discard changes?' }).getByRole('button', { name: 'Discard changes' }).click();
  await expect(page.locator('input[name=title]')).toHaveValue('Harbour notes');
  await publishing.getByText('Manage publication').click();
  await publishing.getByRole('button', { name: 'Unpublish' }).click();
  await page.getByRole('dialog', { name: 'Unpublish?' }).getByRole('button', { name: 'Unpublish' }).click();
  await expect(publishing.getByText('Draft', { exact: true })).toBeVisible();
  expect((await page.request.get(`/articles/${recordId}`)).status()).toBe(404);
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

  const picker = page.locator('[data-reference-picker]:has([name=related])');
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

test('saves fields from tabs and the publishing sidebar together', async ({ page }) => {
  await page.goto('/admin/guides/new');
  const content = page.getByRole('tab', { name: 'Content' });
  const metadata = page.getByRole('tab', { name: 'Metadata' });
  const review = page.getByRole('tab', { name: 'Review' });
  const save = page.getByRole('button', { name: 'Save draft' });

  await expect(content).toHaveAttribute('aria-selected', 'true');
  await page.locator('input[name=title]').fill('Editorial guide');
  await page.getByRole('region', { name: 'Details' }).getByLabel('Category').fill('Reference');
  await metadata.click();
  const priority = page.getByRole('tabpanel', { name: 'Metadata' }).getByLabel('Priority');
  await priority.fill('0');
  await content.click();
  await save.click();
  await expect(metadata).toHaveAttribute('aria-selected', 'true');
  const summary = page.getByRole('tabpanel', { name: 'Metadata' }).getByLabel('Summary');
  await expect(priority).toBeFocused();
  await priority.fill('1');
  await summary.fill('Shared structure');

  await metadata.focus();
  await metadata.press('ArrowRight');
  await expect(review).toBeFocused();
  await page.getByRole('tabpanel', { name: 'Review' }).getByLabel("Editor's note").fill('Reviewed');
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole('button', { name: 'Dark theme' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await save.click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  await expect(page.locator('input[name=title]')).toHaveValue('Editorial guide');
  await expect(page.getByRole('region', { name: 'Details' }).getByLabel('Category')).toHaveValue('Reference');
  await metadata.click();
  await expect(summary).toHaveValue('Shared structure');
  await review.click();
  await expect(page.getByRole('tabpanel', { name: 'Review' }).getByLabel("Editor's note")).toHaveValue('Reviewed');
});

test('opens the tab with a server validation error and keeps submitted fields', async ({ page }) => {
  await page.goto('/admin/guides/new');
  await page.locator('input[name=title]').fill('Guide in progress');
  await page.getByLabel('Category').fill('Reference');
  await page.locator('#editor-form').evaluate(form => { form.noValidate = true; });
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page.getByRole('alert')).toContainText('priority');
  await expect(page.getByRole('tab', { name: 'Metadata' })).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByLabel('Priority')).toHaveAttribute('aria-invalid', 'true');
  await expect(page.getByLabel('Priority')).toHaveAccessibleDescription(/required/);
  await expect(page.getByLabel('Category')).toHaveValue('Reference');
  await page.getByRole('tab', { name: 'Content' }).click();
  await expect(page.locator('input[name=title]')).toHaveValue('Guide in progress');
});


test.describe('editor without JavaScript', () => {
  test.use({ javaScriptEnabled: false });

  test('shows each field group and saves the sidebar with the main form', async ({ page }) => {
    await page.goto('/admin/guides/new');
    await expect(page.getByRole('tablist')).toHaveCount(0);
    for (const heading of ['Content', 'Metadata', 'Review', 'Details']) {
      await expect(page.getByRole('heading', { name: heading, exact: true })).toBeVisible();
    }
    await page.locator('input[name=title]').fill('Guide without scripts');
    await page.getByLabel('Priority').fill('1');
    await page.getByLabel('Category').fill('Reference');
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit\?notice=saved$/);
    await expect(page.getByLabel('Category')).toHaveValue('Reference');
  });
});

test('shows derived values as hints and restores them when an override is cleared', async ({ page }) => {
  await page.goto('/admin/guides/new');
  await page.locator('input[name=title]').fill('Harbour');
  const metadata = page.getByRole('tab', { name: 'Metadata' });
  await metadata.click();
  await page.getByLabel('Priority').fill('1');
  const save = page.getByRole('button', { name: 'Save draft' });
  await save.click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  await metadata.click();
  const heading = page.locator('[name=display_heading]');
  const featured = page.locator('[name=featured]');
  await expect(featured).toHaveValue('');
  await featured.selectOption('false');
  await expect(heading).toHaveValue('');
  await expect(heading).toHaveAttribute('placeholder', 'Harbour guide');
  await heading.fill('Manual headline');
  await save.click();
  await expect(page.getByText('Draft saved', { exact: true })).toBeVisible();
  await metadata.click();
  await expect(heading).toHaveValue('Manual headline');
  await expect(featured).toHaveValue('false');
  await featured.selectOption('');
  await heading.clear();
  await page.getByRole('button', { name: 'Publish now' }).click();
  await expect(page.locator('[data-publish-panel]')).toHaveAttribute('data-status', 'published');
  await expect(page.locator('[name=edition_date]')).toHaveValue('');
  await expect(page.getByRole('region', { name: 'Details' }).getByText(/Fallback: \d{4}-\d{2}-\d{2}/)).toBeVisible();
  await metadata.click();
  await expect(heading).toHaveValue('');
  await expect(heading).toHaveAttribute('placeholder', 'Harbour guide');
  await page.getByRole('button', { name: 'Preview', exact: true }).click();
  const preview = page.getByRole('dialog', { name: 'Draft preview' });
  await expect(preview.getByText('API response', { exact: true })).toBeVisible();
  const response = JSON.parse(await preview.locator('[data-json-source]').textContent());
  expect(response.data.getDocument.data.display_heading).toBe('Harbour guide');
  expect(response.data.getDocument.data.featured).toBe(true);
  expect(response.data.getDocument.derivedFields).toContain('display_heading');
});

test('previews unsaved SEO, opens the invalid section and clears overrides', async ({ page }) => {
  const rejected = await page.request.post('/admin/articles/seo-preview', { form: { csrf_token: 'invalid' } });
  expect(rejected.status()).toBe(403);
  const title = page.locator('input[name=title]');
  await title.fill('Harbour');
  await page.getByLabel('Summary').fill('Read about the harbour.');
  const seo = page.getByRole('tab', { name: 'SEO', exact: true });
  await seo.click();
  const result = page.getByRole('region', { name: 'Search result preview' });
  await expect(result.getByText('Harbour', { exact: true })).toBeVisible();
  await expect(result.getByText('Read about the harbour.', { exact: true })).toBeVisible();
  const seoTitle = page.getByLabel('SEO title');
  await expect(seoTitle).toHaveValue('');
  await expect(seoTitle).toHaveAttribute('placeholder', 'Harbour');
  await seoTitle.fill('Explore Gdańsk');
  await expect(result.getByText('Explore Gdańsk', { exact: true })).toBeVisible();
  await expect(page.getByText('14 / 60 characters', { exact: true })).toBeVisible();

  await page.getByText('Canonical URL and indexing', { exact: true }).click();
  const canonical = page.getByLabel('Canonical URL', { exact: true });
  await canonical.fill('//invalid.test');
  const save = page.getByRole('button', { name: 'Save draft' });
  await save.click();
  await expect(page.getByRole('alert')).toContainText('seo.canonical');
  await expect(seo).toHaveAttribute('aria-selected', 'true');
  await expect(canonical).toBeVisible();
  await expect(seoTitle).toHaveValue('Explore Gdańsk');
  await canonical.clear();
  await save.click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole('button', { name: 'Dark theme' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await seo.click();
  await expect(result.getByText(/\/articles\/[0-9a-f]+/)).toBeVisible();
  await expect(seoTitle).toHaveValue('Explore Gdańsk');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await seoTitle.clear();
  await expect(result.getByText('Harbour', { exact: true })).toBeVisible();
  await save.click();

  await page.getByRole('button', { name: 'Preview', exact: true }).click();
  const preview = page.getByRole('dialog', { name: 'Draft preview' });
  const response = JSON.parse(await preview.locator('[data-json-source]').textContent());
  expect(response.data.getDocument.data.seo.title).toBe('Harbour');
  expect(response.data.getDocument.seoOverriddenFields).toEqual([]);
});

test('schedules a saved revision, rejects past times and cancels the schedule', async ({ page }) => {
  await page.locator('input[name=title]').fill('Scheduled notes');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const publishing = page.getByRole('complementary', { name: 'Publishing' });

  await publishing.getByRole('button', { name: 'Schedule publication' }).click();
  let dialog = page.getByRole('dialog', { name: 'Schedule publication' });
  await dialog.getByLabel('Publish date and time (UTC)').fill('2000-01-01T09:00:00');
  await dialog.getByRole('button', { name: 'Save schedule' }).click();
  dialog = page.getByRole('dialog', { name: 'Schedule publication' });
  await expect(dialog.getByRole('alert')).toContainText('future time');
  await expect(dialog.getByLabel('Publish date and time (UTC)')).toHaveValue(/^2000-01-01T09:00(:00)?$/);

  await dialog.getByLabel('Publish date and time (UTC)').fill('2099-06-01T09:30:00');
  await dialog.getByRole('button', { name: 'Save schedule' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const schedule = publishing.getByRole('region', { name: 'Publication schedule' });
  await expect(schedule.getByText('Scheduled', { exact: true })).toBeVisible();
  await expect(schedule.locator('time')).toHaveAttribute('datetime', '2099-06-01T09:30:00Z');
  const editUrl = page.url();

  // A later draft leaves the pinned schedule in place.
  await page.locator('input[name=title]').fill('Scheduled notes, revised');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(schedule.getByText('Scheduled', { exact: true })).toBeVisible();
  await page.goto('/admin/articles');
  const row = page.getByRole('row', { name: /Scheduled notes, revised/ });
  await expect(row.getByText('Scheduled', { exact: true })).toBeVisible();

  await page.goto(editUrl);
  await publishing.getByRole('button', { name: 'Change schedule' }).click();
  await page.getByRole('dialog', { name: 'Change schedule' })
    .getByRole('button', { name: 'Cancel schedule' }).click();
  await expect(publishing.getByRole('button', { name: 'Schedule publication' })).toBeVisible();
  await expect(schedule.getByText('Scheduled', { exact: true })).toHaveCount(0);
});

test('uploads media, sets its focal point and picks it as an article cover', async ({ page }) => {
  // A 4 × 2 PNG; the server reads its type and size from the content.
  const png = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR4nGM4UWEDRwzIHACe2gvhFuP11QAAAABJRU5ErkJggg==',
    'base64',
  );
  await page.goto('/admin/media');
  await page.locator('[data-media-file]').setInputFiles({ name: 'page.html', mimeType: 'image/png', buffer: Buffer.from('<html>') });
  await expect(page.getByRole('alert')).toContainText('This file type is not accepted');

  await page.locator('[data-media-file]').setInputFiles({ name: 'Harbour.png', mimeType: 'image/png', buffer: png });
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const facts = page.getByRole('region', { name: 'File' });
  await expect(facts.getByText('4 × 2 px')).toBeVisible();
  const image = facts.locator('[data-focal-picker] img');
  await expect(image).toHaveJSProperty('naturalWidth', 4);
  const box = await image.boundingBox();
  expect(box.width).toBeGreaterThan(0);
  await page.mouse.click(box.x + box.width * 0.25, box.y + box.height * 0.75);
  const focalX = page.locator('[name=focal_x]');
  const focalY = page.locator('[name=focal_y]');
  await expect(focalX).not.toHaveValue('');
  expect(Number(await focalX.inputValue())).toBeCloseTo(0.25, 1);
  expect(Number(await focalY.inputValue())).toBeCloseTo(0.75, 1);
  const chosen = Number(await focalX.inputValue());
  await page.locator('[name=alt]').fill('Harbour at dusk');
  await page.getByRole('button', { name: 'Publish changes' }).click();
  await expect(page.getByRole('complementary', { name: 'Publishing' }).getByText('Published', { exact: true })).toBeVisible();
  expect(Number(await focalX.inputValue())).toBe(chosen);
  const publicUrl = await facts.locator('a').getAttribute('href');
  const response = await page.request.get(publicUrl);
  expect(response.headers()['content-type']).toBe('image/png');
  expect(Buffer.from(await response.body()).equals(png)).toBe(true);

  await page.goto('/admin/media');
  await page.locator('[data-media-file]').setInputFiles({ name: 'Harbour notes.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.7\n') });
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  await page.goto('/admin/articles/new');
  await page.locator('input[name=title]').fill('Harbour story');
  const cover = page.locator('[data-reference-picker]:has([name=cover]) [role=combobox]');
  await cover.fill('harb');
  const coverOptions = page.locator('[data-reference-picker]:has([name=cover])').getByRole('option');
  await expect(coverOptions).toHaveCount(1);
  await expect(coverOptions.locator('img')).toHaveCount(1);
  await coverOptions.click();
  await expect(page.locator('[data-reference-picker]:has([name=cover]) .reference-thumb')).toBeVisible();
  const gallery = page.locator('[data-field-name=gallery]');
  await gallery.getByRole('button', { name: 'Add reference' }).click();
  await gallery.getByRole('combobox').last().fill('harb');
  await gallery.getByRole('option', { name: /Harbour/ }).click();
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  await expect(cover).toHaveValue('Harbour');
  await expect(gallery.getByRole('combobox')).toHaveValue('Harbour');

  const preview = await page.request.get(page.url().replace('/edit', '/preview'));
  const html = await preview.text();
  expect(html).toContain('alt="Harbour at dusk"');
});

test('inserts a library image into rich text with per-use alt text and caption', async ({ page }) => {
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR4nGM4UWEDRwzIHACe2gvhFuP11QAAAABJRU5ErkJggg==', 'base64');
  await page.goto('/admin/media');
  await page.locator('[data-media-file]').setInputFiles({ name: 'Lighthouse.png', mimeType: 'image/png', buffer: png });
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const mediaId = page.url().split('/records/')[1].split('/')[0];

  await page.goto('/admin/articles/new');
  await page.locator('input[name=title]').fill('Coastline');
  const editor = page.locator('[data-rich-editor]').first();
  await editor.locator('.rich-content').click();
  await page.keyboard.type('Before the image');
  await editor.getByRole('button', { name: 'Image from the media library' }).click();
  const panel = editor.getByRole('group', { name: 'Image' });
  await expect(panel.getByRole('button', { name: 'Remove image' })).toBeHidden();
  await panel.getByLabel('Search images').fill('light');
  await panel.getByRole('button', { name: 'Lighthouse' }).click();
  await panel.getByLabel('Alternative text').fill('Lighthouse <at> dawn');
  await panel.getByLabel('Caption').fill('Hel & beyond');
  await panel.getByRole('button', { name: 'Insert image' }).click();
  await expect(editor.locator('.rich-content figure img')).toHaveAttribute('alt', 'Lighthouse <at> dawn');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const saved = JSON.parse(await page.locator('textarea[name=body]').inputValue());
  expect(saved.content.at(-1)).toEqual({ type: 'image', attrs: { media: mediaId, alt: 'Lighthouse <at> dawn', caption: 'Hel & beyond' } });
  const figure = editor.locator('.rich-content figure');
  await expect(figure.locator('figcaption')).toHaveText('Hel & beyond');

  await figure.click();
  await editor.getByRole('button', { name: 'Image from the media library' }).click();
  await expect(panel.getByRole('button', { name: 'Update image' })).toBeVisible();
  await panel.getByLabel('Caption').fill('');
  await panel.getByRole('button', { name: 'Update image' }).click();
  await expect(figure.locator('figcaption')).toHaveCount(0);
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const preview = await page.request.get(page.url().replace('/edit', '/preview'));
  const html = await preview.text();
  expect(html).toContain('alt="Lighthouse &lt;at&gt; dawn"');
  expect(html).toContain(`/admin/media/${mediaId}/large.webp`);
  expect(html).not.toContain('<figcaption>');
});

test('edits a rich text table and saves the merge-ready cell model', async ({ page }) => {
  await page.locator('input[name=title]').fill('Tide table');
  const editor = page.locator('[data-rich-editor]').first();
  const bar = editor.getByRole('group', { name: 'Table' });
  await editor.locator('.rich-content').click();
  await expect(bar).toBeHidden();
  await editor.getByRole('button', { name: 'Table', exact: true }).click();
  await expect(bar).toBeVisible();
  await expect(bar.getByRole('button', { name: 'Header row' })).toHaveAttribute('aria-pressed', 'true');
  await expect(editor.locator('.rich-content th')).toHaveCount(3);

  await bar.getByRole('button', { name: 'Delete column' }).click();
  await page.keyboard.type('Port');
  await page.keyboard.press('Tab');
  await page.keyboard.type('High <tide>');
  await page.keyboard.press('Tab');
  await page.keyboard.type('Gdańsk');
  await page.keyboard.press('Tab');
  await page.keyboard.type('06:10 & 18:30');
  await bar.getByRole('button', { name: 'Add row' }).click();
  await expect(editor.locator('.rich-content tr')).toHaveCount(4);
  await editor.locator('.rich-content tr').last().locator('td').first().click();
  await bar.getByRole('button', { name: 'Delete row' }).click();
  await editor.locator('.rich-content tr').last().locator('td').first().click();
  await bar.getByRole('button', { name: 'Delete row' }).click();
  await expect(editor.locator('.rich-content tr')).toHaveCount(2);
  await bar.getByLabel('Table caption').fill('Tides "today"');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const saved = JSON.parse(await page.locator('textarea[name=body]').inputValue());
  const cell = (type, text) => ({ type, content: [{ type: 'paragraph', content: [{ type: 'text', text }] }] });
  expect(saved.content.find(node => node.type === 'table')).toEqual({
    type: 'table',
    attrs: { caption: 'Tides "today"' },
    content: [
      { type: 'tableRow', content: [cell('tableHeader', 'Port'), cell('tableHeader', 'High <tide>')] },
      { type: 'tableRow', content: [cell('tableCell', 'Gdańsk'), cell('tableCell', '06:10 & 18:30')] },
    ],
  });
  await editor.locator('.rich-content td').first().click();
  await expect(bar.getByLabel('Table caption')).toHaveValue('Tides "today"');

  const html = await (await page.request.get(page.url().replace('/edit', '/preview'))).text();
  expect(html).toContain('<table><caption>Tides &quot;today&quot;</caption><tbody><tr><th scope="col"><p>Port</p></th><th scope="col"><p>High &lt;tide&gt;</p></th></tr><tr><td><p>Gdańsk</p></td><td><p>06:10 &amp; 18:30</p></td></tr></tbody></table>');
});

test('edits a table field within its header, size and cell rules', async ({ page }) => {
  await page.locator('input[name=title]').fill('Ferry prices');
  const editor = page.locator('[data-rich-editor][data-table-field]');
  const bar = editor.getByRole('group', { name: 'Table' });
  await expect(editor.getByRole('button', { name: 'Image from the media library' })).toHaveCount(0);
  await expect(editor.getByRole('button', { name: 'Link (Ctrl+K)' })).toBeVisible();
  await expect(editor.locator('th')).toHaveCount(5);
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  await expect(page.locator('textarea[name=prices]')).toHaveValue('');

  await editor.locator('th').nth(2).click();
  await expect(bar.getByRole('button', { name: 'Header row' })).toHaveCount(0);
  await expect(bar.getByRole('button', { name: 'Add column' })).toBeDisabled();
  await bar.getByRole('button', { name: 'Delete column' }).click();
  await editor.locator('th').first().click();
  await page.keyboard.type('Route');
  await page.keyboard.press('Tab');
  await page.keyboard.type('Adult');
  await editor.locator('tr').nth(1).locator('th').click();
  await page.keyboard.type('Hel');
  await page.keyboard.press('Tab');
  await page.keyboard.type('40 zł');
  await editor.locator('tr').last().locator('td').click();
  await bar.getByRole('button', { name: 'Delete row' }).click();
  await bar.getByLabel('Table caption').fill('Summer');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const cell = (type, text) => ({ type, content: [{ type: 'paragraph', content: [{ type: 'text', text }] }] });
  expect(JSON.parse(await page.locator('textarea[name=prices]').inputValue())).toEqual({
    type: 'table',
    attrs: { caption: 'Summer' },
    content: [
      { type: 'tableRow', content: [cell('tableHeader', 'Route'), cell('tableHeader', 'Adult')] },
      { type: 'tableRow', content: [cell('tableHeader', 'Hel'), cell('tableCell', '40 zł')] },
    ],
  });
  const html = await (await page.request.get(page.url().replace('/edit', '/preview'))).text();
  expect(html).toContain('<table><caption>Summer</caption><tbody><tr><th scope="col"><p>Route</p></th><th scope="col"><p>Adult</p></th></tr><tr><th scope="row"><p>Hel</p></th><td><p>40 zł</p></td></tr></tbody></table>');
});

test('edits a collection as a grid and keeps the collection value', async ({ page, browser }) => {
  await page.locator('input[name=title]').fill('Ferry stops');
  const grid = page.locator('[data-field-name=stops]');
  const add = grid.getByRole('button', { name: /Add item/ });
  for (const [port, minutes] of [['Hel', '0'], ['Jastarnia', '25'], ['Gdynia', '60']]) {
    await add.click();
    await grid.getByLabel('Port').last().fill(port);
    await grid.getByLabel('Minutes').last().fill(minutes);
  }
  await grid.getByLabel('Kind').nth(1).selectOption('bus');
  await grid.getByLabel('Night').last().check();
  await grid.getByRole('button', { name: 'Move item up' }).last().click();
  await grid.getByRole('button', { name: 'Remove item' }).first().click();
  const head = grid.locator('.collection-table-head span');
  await expect(head.first()).toHaveText('Port');
  const [label, cell] = [await head.first().boundingBox(), await grid.getByLabel('Port').first().boundingBox()];
  expect(Math.abs(label.x - cell.x)).toBeLessThan(12);
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  // The preview dialog embeds the GraphQL response for the saved draft.
  const read = async () => {
    const html = await (await page.request.get(page.url())).text();
    const source = html.match(/<script type='application\/json' data-json-source>(.*?)<\/script>/s)[1];
    return JSON.stringify(JSON.parse(source)).match(/"stops":(\[.*?\])/)[1];
  };
  expect(JSON.parse(await read())).toEqual([
    { port: 'Gdynia', minutes: 60, night: true },
    { port: 'Jastarnia', minutes: 25, kind: 'bus', night: false },
  ]);

  // Without scripts the same rows stay editable and save the same value.
  const context = await browser.newContext({ javaScriptEnabled: false, storageState: await page.context().storageState() });
  const plain = await context.newPage();
  await plain.goto(page.url());
  await plain.locator('[data-field-name=stops]').getByLabel('Port').first().fill('Gdynia Główna');
  await plain.getByRole('button', { name: 'Save draft' }).click();
  await expect(plain).toHaveURL(/\?notice=saved$/);
  await context.close();
  expect(JSON.parse(await read())[0].port).toBe('Gdynia Główna');
});

test('merges and splits rich text table cells', async ({ page }) => {
  await page.locator('input[name=title]').fill('Merged timetable');
  const editor = page.locator('[data-rich-editor]').first();
  const bar = editor.getByRole('group', { name: 'Table' });
  await editor.locator('.rich-content').click();
  await editor.getByRole('button', { name: 'Table', exact: true }).click();
  const merge = bar.getByRole('button', { name: 'Merge cells' });
  const split = bar.getByRole('button', { name: 'Split cell' });
  await expect(merge).toBeDisabled();
  await page.keyboard.type('Summer');

  // Drag across the first two header cells to select them.
  const [from, to] = [await editor.locator('th').nth(0).boundingBox(), await editor.locator('th').nth(1).boundingBox()];
  await page.mouse.move(from.x + 10, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 5 });
  await page.mouse.up();
  await expect(merge).toBeEnabled();
  await merge.click();
  await expect(editor.locator('th[colspan="2"]')).toHaveCount(1);
  await expect(split).toBeEnabled();
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const saved = JSON.parse(await page.locator('textarea[name=body]').inputValue());
  const table = saved.content.find(node => node.type === 'table');
  expect(table.content[0].content[0]).toMatchObject({ type: 'tableHeader', attrs: { colspan: 2 } });
  expect(table.content[0].content).toHaveLength(2);
  const html = await (await page.request.get(page.url().replace('/edit', '/preview'))).text();
  expect(html).toContain('<th scope="col" colspan="2"><p>Summer</p></th>');

  await editor.locator('th[colspan="2"]').click();
  await split.click();
  await expect(editor.locator('th[colspan]')).toHaveCount(0);
  await expect(editor.locator('tr').first().locator('th')).toHaveCount(3);
});

test('shows labels and help, and keeps hidden and read-only values when saving', async ({ page }) => {
  const graphql = async query => (await (await page.request.post('/graphql', {
    data: { query }, headers: { Authorization: 'Bearer local-browser-graphql' },
  })).json()).data;
  const created = await graphql('mutation { createDocument(type: "guides", data: {title: "Tides", priority: 1, import_ref: "CMS-42 <legacy>", sync_token: "s-1"}) { id } }');
  const id = created.createDocument.id;
  await page.goto(`/admin/records/${id}/edit`);

  await expect(page.locator('input[name=import_ref]')).toHaveCount(0);
  await expect(page.getByText('Import reference')).toBeVisible();
  await expect(page.getByText('CMS-42 <legacy>', { exact: true })).toBeVisible();
  await page.getByRole('tab', { name: 'Review' }).click();
  const note = page.getByRole('tabpanel', { name: 'Review' }).getByLabel("Editor's note");
  await expect(note).toHaveAccessibleDescription('Visible to editors <only>.');
  await expect(page.locator('[name=sync_token]')).toHaveCount(0);
  await expect(page.getByText('Sync token')).toHaveCount(0);
  await note.fill('Checked');
  await Promise.all([
    page.waitForResponse(response => response.request().method() === 'POST' && response.url().includes(id)),
    page.getByRole('button', { name: 'Save draft' }).click(),
  ]);
  await page.getByRole('tab', { name: 'Review' }).click();
  await expect(page.getByRole('tabpanel', { name: 'Review' }).getByLabel("Editor's note")).toHaveValue('Checked');

  // The preview dialog embeds the GraphQL response for the saved draft.
  const html = await (await page.request.get(page.url())).text();
  const data = JSON.stringify(JSON.parse(html.match(/<script type='application\/json' data-json-source>(.*?)<\/script>/s)[1]));
  expect(data).toContain('"import_ref":"CMS-42 <legacy>"');
  expect(data).toContain('"sync_token":"s-1"');
  expect(data).toContain('"internal_note":"Checked"');
});

test('links nested help to new collection rows', async ({ page }) => {
  const grid = page.locator('[data-field-name=stops]');
  await grid.getByRole('button', { name: /Add item/ }).click();
  await grid.getByRole('button', { name: /Add item/ }).click();
  await expect(grid.getByLabel('Port').last()).toHaveAccessibleDescription('Harbour name as printed on tickets.');
  await expect(grid.locator('[id="stops.1.port-help"]')).toHaveCount(1);
});

test('keeps a pasted video link and renders a click-to-load player', async ({ page }) => {
  await page.locator('input[name=title]').fill('Ferry video');
  const field = page.locator('[data-video-field]');
  const link = field.getByLabel('Video');
  await expect(page.locator('textarea[name=clip]')).toBeHidden();
  await field.getByRole('textbox', { name: 'Video' }).fill('https://example.com/watch?v=dQw4w9WgXcQ');
  await expect(field.locator('.video-field__status')).toHaveText('Use a YouTube, Vimeo or Dailymotion video link.');
  await link.fill('https://youtu.be/dQw4w9WgXcQ?si=share');
  await link.press('Tab');
  // The test server has no network: the lookup fails, the link is kept.
  await expect(field.locator('.video-card')).toBeVisible();
  await field.getByLabel('Caption').fill('Departure <08:15>');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const saved = JSON.parse(await page.locator('textarea[name=clip]').inputValue());
  expect(saved).toMatchObject({
    provider: 'youtube', id: 'dQw4w9WgXcQ', url: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ', caption: 'Departure <08:15>',
  });
  await expect(field.getByLabel('Video')).toHaveValue('https://www.youtube.com/watch?v=dQw4w9WgXcQ');
  await expect(field.getByLabel('Caption')).toHaveValue('Departure <08:15>');

  const html = await (await page.request.get(page.url().replace('/edit', '/preview'))).text();
  expect(html).toContain('<figcaption>Departure &lt;08:15&gt;</figcaption>');
  expect(html).toContain('data-player="https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?autoplay=1"');
  expect(html).not.toContain('<iframe');
  await page.goto(page.url().replace('/edit', '/preview'));
  await page.getByRole('link', { name: /Play video/ }).click();
  await expect(page.locator('iframe')).toHaveAttribute('src', 'https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?autoplay=1');
});

test('embeds a map in rich text that loads on click', async ({ page }) => {
  await page.locator('input[name=title]').fill('Harbour map');
  const editor = page.locator('[data-rich-editor]').first();
  await editor.locator('.rich-content').click();
  await page.keyboard.type('Where to find us');
  await editor.getByRole('button', { name: 'Embed a video, post or map' }).click();
  const panel = editor.getByRole('group', { name: 'Embed' });
  await panel.getByLabel('Embed link').fill('https://example.com/page');
  await expect(panel.locator('[data-rich-embed-status]')).toContainText('Use a YouTube');
  await expect(panel.getByRole('button', { name: 'Insert embed' })).toBeDisabled();
  await panel.getByLabel('Embed link').fill('https://www.openstreetmap.org/#map=16/54.44690/18.57170');
  await expect(panel.locator('[data-rich-embed-preview]')).toContainText('OpenStreetMap');
  await panel.getByLabel('Caption').fill('Pier <south>');
  await panel.getByRole('button', { name: 'Insert embed' }).click();
  await expect(editor.locator('.rich-content .rich-embed')).toContainText('Pier <south>');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);

  const saved = JSON.parse(await page.locator('textarea[name=body]').inputValue());
  expect(saved.content.at(-1)).toEqual({
    type: 'embed',
    attrs: { provider: 'openstreetmap', url: 'https://www.openstreetmap.org/#map=16/54.44690/18.57170', caption: 'Pier <south>' },
  });
  await editor.locator('.rich-content .rich-embed').click();
  await editor.getByRole('button', { name: 'Embed a video, post or map' }).click();
  await expect(panel.getByRole('button', { name: 'Update embed' })).toBeVisible();
  await panel.getByRole('button', { name: 'Cancel' }).click();

  await page.goto(page.url().replace('/edit', '/preview'));
  await expect(page.locator('figcaption')).toHaveText('Pier <south>');
  await expect(page.locator('iframe')).toHaveCount(0);
  await page.getByRole('link', { name: /Show map: 54.4469, 18.5717 \(OpenStreetMap\)/ }).click();
  await expect(page.locator('iframe')).toHaveAttribute('src', /^https:\/\/www\.openstreetmap\.org\/export\/embed\.html\?bbox=/);
});

test('places a record card in rich text and marks one that is not published', async ({ page }) => {
  await page.goto('/admin/reviewers/new');
  await page.locator('input[name=name]').fill('Ada <Pier>');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const reviewer = new URL(page.url()).pathname.split('/')[3];

  await page.goto('/admin/articles/new');
  await page.locator('input[name=title]').fill('Harbour people');
  const editor = page.locator('[data-rich-editor]').first();
  await editor.locator('.rich-content').click();
  await page.keyboard.type('Meet the crew');
  await editor.getByRole('button', { name: 'Record', exact: true }).click();
  const panel = editor.getByRole('group', { name: 'Record' });
  await expect(panel.getByLabel('Record type').locator('option')).toHaveText(['Reviewer', 'Guide']);
  const insert = panel.getByRole('button', { name: 'Insert record' });
  await panel.getByLabel('Search records').fill('nobody');
  await expect(panel).toContainText('No matching records.');
  await expect(insert).toBeDisabled();
  await panel.getByLabel('Search records').fill('ada');
  await panel.getByRole('button', { name: /Ada <Pier>/ }).click();
  await insert.click();
  const card = editor.locator('[data-record-id]');
  await expect(card).toContainText('Ada <Pier>');
  await expect(card).toContainText('Reviewer · Not published');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const saved = JSON.parse(await page.locator('textarea[name=body]').inputValue());
  expect(saved.content.at(-1)).toEqual({ type: 'record', attrs: { type: 'reviewers', id: reviewer } });

  // After a reload the name and the note come from the page.
  await expect(card).toContainText('Ada <Pier>');
  await expect(card).toContainText('Reviewer · Not published');
  await card.click();
  await editor.getByRole('button', { name: 'Record', exact: true }).click();
  await expect(panel.getByRole('button', { name: 'Replace record' })).toBeEnabled();
  await panel.getByRole('button', { name: 'Remove record' }).click();
  await expect(card).toHaveCount(0);

  // Fields without `records` offer no cards.
  const blocks = page.locator('[data-field-name=body_blocks]');
  await blocks.getByRole('button', { name: 'Add block' }).click();
  await expect(blocks.getByRole('button', { name: 'Record', exact: true })).toHaveCount(0);
});

test('builds a menu from links, records and headings with the keyboard', async ({ page }) => {
  await page.goto('/admin/reviewers/new');
  await page.locator('input[name=name]').fill('Menu <Crew>');
  await page.getByRole('button', { name: 'Save draft' }).click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  const reviewer = new URL(page.url()).pathname.split('/')[3];

  await page.goto('/admin/main_menu/new');
  const editor = page.locator('[data-menu-editor]');
  const tree = editor.locator('[data-menu-tree]');
  const form = editor.getByRole('group', { name: 'Selected item' });
  const save = page.getByRole('button', { name: 'Save draft' });
  await expect(editor.locator('textarea')).toBeHidden();
  await expect(tree).toContainText('This menu has no items.');
  await expect(form).toBeHidden();

  await editor.getByRole('button', { name: 'Add item', exact: true }).click();
  await form.getByLabel('Links to').selectOption('heading');
  await form.getByLabel('Label (en)').fill('Company');
  await form.getByLabel('Label (de)').fill('Firma');
  await editor.getByRole('button', { name: 'Add item', exact: true }).click();
  await form.getByLabel('Links to').selectOption('url');
  await form.getByRole('textbox', { name: 'Address' }).fill('contact');
  await form.getByLabel('Label (en)').fill('Contact');
  await save.click();

  // The server names the broken rule and the editor opens the item it is about.
  await expect(editor.locator('..')).toContainText('a path such as /contact');
  await expect(tree.locator('[aria-current]')).toContainText('Needs a correction');
  await form.getByRole('textbox', { name: 'Address' }).fill('/contact');
  await expect(tree).not.toContainText('Needs a correction');

  await editor.getByRole('button', { name: 'Add item', exact: true }).click();
  await form.getByLabel('Record type').selectOption({ label: 'Reviewer' });
  const picker = form.getByRole('combobox', { name: 'Record', exact: true });
  await picker.fill('menu');
  await form.getByRole('option', { name: /Menu <Crew>/ }).click();
  const chosen = tree.getByRole('button', { name: /Menu <Crew>/ });
  await expect(chosen).toContainText('Reviewer · Not published');
  await form.getByLabel('Shown in').selectOption('only');
  await form.getByLabel('de', { exact: true }).check();

  await chosen.press('Alt+ArrowUp');
  await expect(chosen).toBeFocused();
  await chosen.press('Alt+ArrowRight');
  await expect(editor.getByRole('status')).toHaveText('Menu <Crew>: item 1 of 1 on level 2.');
  await expect(chosen).toBeFocused();
  await expect(form.getByRole('button', { name: 'Add item inside' })).toBeDisabled();
  await expect(form.getByRole('button', { name: 'Move in' })).toBeDisabled();

  await editor.getByLabel('Preview in').selectOption('de');
  await expect(tree.getByRole('button', { name: /Firma/ })).toBeVisible();
  await editor.getByLabel('Preview in').selectOption('en');
  await expect(chosen).toContainText('Hidden in en');
  await save.click();
  await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
  expect(JSON.parse(await editor.locator('textarea').inputValue())).toEqual([
    {
      label: { en: 'Company', de: 'Firma' },
      children: [{ record: { type: 'reviewers', id: reviewer }, locales: { only: ['de'] } }],
    },
    { label: 'Contact', url: '/contact' },
  ]);

  // After a reload the name and the note come from the page.
  await expect(chosen).toContainText('Reviewer · Not published · Only de');
  await tree.getByRole('button', { name: /Company/ }).click();
  await form.getByRole('button', { name: 'Remove with 1 below' }).click();
  await expect(tree.getByRole('button')).toHaveCount(1);
  await expect(page.locator('[data-editor-dirty]')).toHaveText('Unsaved changes');
});

for (const [colorScheme, width] of [['light', 1440], ['dark', 390]]) {
  test(`edits and publishes a vocabulary term in the ${colorScheme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    await page.evaluate(t => localStorage.setItem('seder-theme', t), colorScheme);
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/admin/dashboard');
    await expect(page.locator('html')).toHaveAttribute('data-theme', colorScheme);
    await expect(page.getByRole('heading', { name: 'Vocabularies' })).toBeVisible();
    const componentForm = await page.request.get('/admin/callouts/new');
    expect(componentForm.ok()).toBe(true);
    expect(await componentForm.text()).toContain('New Callout');

    const topicsLink = page.getByRole('navigation', { name: 'Administration' }).getByRole('link', { name: 'Topics' });
    await topicsLink.press('Enter');
    await expect(page).toHaveURL(/\/admin\/topics$/);
    await expect(topicsLink).toHaveClass(/active/);
    await page.getByRole('link', { name: 'New Topic' }).first().press('Enter');

    const parentPicker = page.locator('[data-reference-type=topics]');
    await expect(parentPicker.getByRole('combobox')).toBeVisible();
    const rootName = `Research (${colorScheme})`;
    const rootResponse = await page.request.post('/graphql', {
      headers: { Authorization: 'Bearer local-browser-graphql' },
      data: {
        query: 'mutation ($data: JSON!) { createDocument(type: "topics", data: $data) { id } }',
        variables: { data: { name: rootName, description: 'Parent term' } },
      },
    });
    const root = (await rootResponse.json()).data.createDocument.id;
    await parentPicker.getByRole('combobox').fill(rootName);
    await parentPicker.getByRole('option', { name: /^Research/ }).click();
    const topicName = `Maritime history (${colorScheme})`;
    const initialDescription = 'Ships, harbours and their communities.';
    const savedDescription = 'Ships, harbours and the people who worked there.';
    await page.locator('[name=name]').fill(topicName);
    await page.getByLabel('Topic description').fill(initialDescription);
    await page.getByRole('button', { name: 'Save draft' }).press('Enter');
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
    const topicId = new URL(page.url()).pathname.split('/')[3];

    const getDocument = async id => {
      const response = await page.request.post('/graphql', {
        data: {
          query: 'query ($id: String!) { getDocument(id: $id) { type data } }',
          variables: { id },
        },
      });
      const result = await response.json();
      expect(result.errors).toBeUndefined();
      return result.data.getDocument;
    };
    expect(await getDocument(topicId)).toBeNull();

    await topicsLink.press('Enter');
    const topicRow = page.getByRole('row').filter({ hasText: topicName });
    await expect(topicRow.locator('td').nth(1)).toHaveText('Draft');
    await topicRow.getByRole('link', { name: `Edit ${topicName}`, exact: true }).press('Enter');
    await expect(page.getByLabel('Topic description')).toHaveValue(initialDescription);
    await page.getByLabel('Topic description').fill(savedDescription);
    await page.getByRole('button', { name: 'Publish now' }).press('Enter');
    await expect(page.getByRole('complementary', { name: 'Publishing' }).getByText('Published', { exact: true })).toBeVisible();
    expect(await getDocument(topicId)).toEqual({
      type: 'topics',
      data: { name: topicName, description: savedDescription, parent: root },
    });
    expect(await page.locator('html').evaluate(root => root.scrollWidth)).toBeLessThanOrEqual(width);

    await page.goto('/admin/flat_labels/new');
    await expect(page.getByRole('heading', { name: 'New Flat label' })).toBeVisible();
    await expect(page.locator('[name=parent]')).toHaveCount(0);

    await page.goto('/admin/articles/new');
    await page.locator('[name=title]').fill(`A vocabulary example (${colorScheme})`);
    await page.getByRole('tab', { name: 'Classification' }).press('Enter');
    const topics = page.locator('[data-field-name=topics]');
    await expect(topics.getByText('Topics', { exact: true })).toBeVisible();
    for (const [label, expected] of [[topicName, /^Maritime history/], [rootName, /^Research/]]) {
      await topics.getByRole('button', { name: 'Add reference' }).press('Enter');
      const picker = topics.locator('[data-reference-type=topics]').last();
      await picker.getByRole('combobox').fill(label);
      await picker.getByRole('option', { name: expected }).click();
    }
    await topics.getByRole('button', { name: 'Move item up' }).last().press('Enter');
    await expect(page.locator('[data-reference-type=flat_labels]').getByRole('combobox')).toBeVisible();
    await page.getByRole('button', { name: 'Publish now' }).press('Enter');
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
    expect((await getDocument(new URL(page.url()).pathname.split('/')[3])).data.topics).toEqual([root, topicId]);

    await page.getByRole('tab', { name: 'Classification' }).press('Enter');
    await topics.getByRole('button', { name: 'Remove item' }).last().press('Enter');
    await expect(topics.getByRole('combobox')).toHaveCount(1);
    const editPath = new URL(page.url()).pathname;
    const [publishResponse] = await Promise.all([
      page.waitForResponse(response => response.request().method() === 'POST'
        && new URL(response.url()).pathname === editPath),
      page.getByRole('button', { name: 'Publish changes' }).press('Enter'),
    ]);
    expect(publishResponse.status()).toBe(303);
    await expect(page.getByRole('complementary', { name: 'Publishing' }).getByText('Published', { exact: true })).toBeVisible();
    expect((await getDocument(new URL(page.url()).pathname.split('/')[3])).data.topics).toEqual([root]);
  });
}

for (const [theme, width] of [['light', 1440], ['dark', 390]]) {
  test(`filters record-backed editor options in the ${theme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.evaluate(t => localStorage.setItem('seder-theme', t), theme);
    await page.setViewportSize({ width, height: 900 });
    const createReviewer = async (name, active) => {
      const response = await page.request.post('/graphql', {
        headers: { Authorization: 'Bearer local-browser-graphql' },
        data: {
          query: 'mutation ($data: JSON!) { createDocument(type: "reviewers", data: $data) { id } }',
          variables: { data: { name, active } },
        },
      });
      const result = await response.json();
      expect(result.errors).toBeUndefined();
      return result.data.createDocument.id;
    };
    const accepted = await createReviewer(`Choice ${theme} eligible`, true);
    const rejected = await createReviewer(`Choice ${theme} unavailable`, false);
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await page.locator('[name=title]').fill(`A reviewed article (${theme})`);
    const picker = page.locator('[data-reference-type=reviewers]');
    const markup = await (await page.request.get('/admin/articles/new')).text();
    const [, list] = markup.match(/data-reference-type='reviewers'[^>]*><input[^>]*list='([^']+)'/);
    await expect(page.locator(`[id="${list}"] [value="${accepted}"]`)).toHaveCount(1);
    await expect(page.locator(`[id="${list}"] [value="${rejected}"]`)).toHaveCount(0);
    await picker.getByRole('combobox').fill(`Choice ${theme}`);
    const options = picker.getByRole('option');
    await expect(options).toHaveCount(1);
    await expect(options.first()).toContainText('eligible');
    await picker.getByRole('combobox').press('Enter');
    await expect(picker.locator('[data-reference-value]')).toHaveValue(accepted);
    await page.getByRole('button', { name: 'Publish now' }).press('Enter');
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
    const id = new URL(page.url()).pathname.split('/')[3];
    const response = await page.request.post('/graphql', {
      data: { query: 'query ($id: String!) { getDocument(id: $id) { data } }', variables: { id } },
    });
    expect((await response.json()).data.getDocument.data.reviewer).toBe(accepted);
  });
}

for (const colorScheme of ['light', 'dark']) {
  test(`recovers reordered collection fields in the ${colorScheme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    await page.evaluate(t => localStorage.setItem('seder-theme', t), colorScheme);
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-theme', colorScheme);
    await page.locator('input[name=title]').fill('Shared field feedback');
    const grid = page.locator('[data-field-name=stops]');
    const add = grid.getByRole('button', { name: 'Add item' });
    await add.press('Enter');
    const ports = grid.getByRole('textbox', { name: /^Port/ });
    await expect(ports.first()).toBeFocused();
    await ports.first().fill('Hel');
    await add.press('Enter');
    const invalidPort = 'Harbour name that is longer than forty characters';
    await ports.last().fill(invalidPort);
    const move = grid.getByRole('button', { name: 'Move item up' }).last();
    await move.press('Enter');
    await expect(grid.getByRole('button', { name: 'Move item up' }).first()).toBeFocused();
    await expect(ports.last()).toHaveValue('Hel');
    await page.getByRole('button', { name: 'Save draft' }).press('Enter');

    await expect(ports.first()).toHaveAttribute('aria-invalid', 'true');
    await expect(ports.first()).toHaveAccessibleDescription(/max_length 40 exceeded.*Harbour name as printed on tickets/);
    await expect(ports.first()).toHaveValue(invalidPort);
    await expect(ports.last()).toHaveAccessibleDescription('Harbour name as printed on tickets.');
    await expect(ports.last()).toHaveValue('Hel');

    for (const width of [390, 768, 1024, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await page.locator('html').evaluate(root => root.scrollWidth)).toBeLessThanOrEqual(width);
      await expect(grid.locator('.field__errors')).toBeVisible();
    }

    const save = page.getByRole('button', { name: 'Save draft' });
    await page.addStyleTag({ content: `:root[data-theme] {
      --accent-action: #336699;
      --danger-soft: #ffdddd;
      --surface: #eeeecc;
      --muted: #669933;
    }` });
    await expect(page.getByRole('button', { name: 'Publish now' })).toHaveCSS('background-color', 'rgb(51, 102, 153)');
    await expect(grid.locator('.field__errors')).toHaveCSS('background-color', 'rgb(255, 221, 221)');
    await expect(page.getByRole('complementary', { name: 'Publishing' })).toHaveCSS('background-color', 'rgb(238, 238, 204)');
    await expect(grid.getByRole('button', { name: 'Move item up' }).first()).toHaveCSS('color', 'rgb(102, 153, 51)');
    await ports.first().fill('Gdynia');
    await save.press('Enter');
    await expect(page).toHaveURL(/\/admin\/records\/[^/]+\/edit$/);
    await expect(ports.first()).toHaveValue('Gdynia');
    await expect(ports.last()).toHaveValue('Hel');
    await expect(grid.locator('.field__errors')).toHaveCount(0);
  });
}

test('shows shared field feedback in the standalone catalogue', async ({ browser }) => {
  const page = await browser.newPage({ viewport: { width: 390, height: 900 }, permissions: ['clipboard-read', 'clipboard-write'] });
  const baseURL = test.info().project.use.baseURL;
  await page.goto(`${baseURL}/admin/login`);
  await page.getByLabel('Username').fill('editor');
  await page.getByLabel('Password').fill('local-browser-test');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page).toHaveURL(/\/admin\/dashboard$/);
  const writes = [];
  page.on('request', request => {
    if (request.method() !== 'GET') writes.push(request.method());
  });
  await page.goto(`${baseURL}/design-system#field`);
  const story = page.locator('#field');
  const displayName = story.getByRole('textbox', { name: 'Display name' });
  await expect(displayName).toHaveAccessibleDescription('This name appears on published articles.');
  await story.getByLabel('State').selectOption('invalid');
  await expect(displayName).toHaveAttribute('aria-invalid', 'true');
  await expect(displayName).toHaveAccessibleDescription('Enter a display name. This name appears on published articles.');
  const theme = await page.locator('html').getAttribute('data-theme');
  await page.getByRole('button', { name: 'Light theme' }).click();
  await expect(page.locator('html')).not.toHaveAttribute('data-theme', theme);
  await expect(displayName).toBeVisible();
  await story.getByRole('button', { name: 'Compact' }).click();
  await story.getByRole('button', { name: 'Copy HTML' }).click();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toContain('aria-describedby="display-name-invalid-error display-name-invalid-help"');

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`${baseURL}/design-system#collection-editor`);
  const list = page.locator('#collection-editor');
  await list.getByRole('button', { name: 'Move item up' }).last().press('Enter');
  await expect(list.getByRole('textbox', { name: 'Heading' }).first()).toHaveValue('Reading notes');

  // Verify every story ID is unique and the Foundations / Atoms / Organisms additions render cleanly.
  const duplicateIds = await page.evaluate(() => {
    const ids = [...document.querySelectorAll('[data-story]')].map(el => el.id);
    return ids.filter((id, idx) => ids.indexOf(id) !== idx);
  });
  expect(duplicateIds).toEqual([]);
  await expect(page.locator('#color .swatch')).toHaveCount(17);
  await expect(page.locator('#typography .type-scale__row')).toHaveCount(10);
  await expect(page.locator('#icon .icon-tile')).toHaveCount(26);
  await expect(page.locator('#role-matrix .role-actions-grid')).toBeAttached();
  await expect(page.locator('#directory-layout .ui-stat-grid')).toBeAttached();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect(writes).toEqual([]);
  await page.close();
});

for (const colorScheme of ['light', 'dark']) {
  test(`uploads media and creates a related term inline via drawers in the ${colorScheme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    await page.evaluate(t => localStorage.setItem('seder-theme', t), colorScheme);
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-theme', colorScheme);
    const unsavedTitle = `Inline drawer draft (${colorScheme})`;
    await page.locator('input[name=title]').fill(unsavedTitle);

    // 1. Inline media upload from an image field without losing the unsaved title.
    const coverPicker = page.locator('[data-reference-type="media:image"]').first();
    await coverPicker.getByRole('button', { name: 'Upload' }).click();
    const mediaDrawer = page.locator('[data-media-drawer]');
    await expect(mediaDrawer).toBeVisible();
    const png = Buffer.from(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mP8z8AAAAMBAQAY3Y2wAAAAAElFTkSuQmCC',
      'base64',
    );
    await mediaDrawer.locator('[data-media-drawer-file]').setInputFiles({
      name: `inline-${colorScheme}.png`,
      mimeType: 'image/png',
      buffer: png,
    });
    await expect(mediaDrawer).toBeHidden();
    await expect(coverPicker.locator('[data-reference-value]')).not.toHaveValue('');
    await expect(page.locator('input[name=title]')).toHaveValue(unsavedTitle);

    // 2. Inline related-record creation and quick-edit in a slide-over drawer.
    const reviewerPicker = page.locator('[data-reference-type=reviewers]').first();
    await reviewerPicker.getByRole('button', { name: 'New' }).click();
    const recordDrawer = page.locator('[data-record-drawer]');
    await expect(recordDrawer).toBeVisible();
    const reviewerName = `Inline Reviewer (${colorScheme})`;
    await recordDrawer.locator('input[name=name]').fill(reviewerName);
    await recordDrawer.getByRole('button', { name: 'Publish now' }).click();
    await expect(recordDrawer).toBeHidden();
    await expect(reviewerPicker.getByRole('combobox')).toHaveValue(reviewerName);
    await expect(page.locator('input[name=title]')).toHaveValue(unsavedTitle);

    await reviewerPicker.getByRole('button', { name: 'Edit' }).click();
    await expect(recordDrawer).toBeVisible();
    const renamedReviewer = `Edited Reviewer (${colorScheme})`;
    await recordDrawer.locator('input[name=name]').fill(renamedReviewer);
    await recordDrawer.getByRole('button', { name: 'Publish now' }).click();
    await expect(recordDrawer).toBeHidden();
    await expect(reviewerPicker.getByRole('combobox')).toHaveValue(renamedReviewer);
    await expect(page.locator('input[name=title]')).toHaveValue(unsavedTitle);
  });
}
