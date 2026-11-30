import {expect, test} from '@playwright/test';
import {deployment} from '../scripts/deployment.mjs';

test.afterEach(async ({page}) => {
  expect(await page.pageErrors()).toEqual([]);
});

const {base} = deployment();
const enHome = `${base}en/`;
const zhHome = `${base}zh/`;
const enDocs = `${base}en/docs/`;
const zhDocs = `${base}zh/docs/`;
const enOverview = `${base}en/start/overview/`;
const enQuickStart = `${base}en/start/quick-start/`;
const zhQuickStart = `${base}zh/start/quick-start/`;

test('root redirects to English by default and supports ?lang=zh', async ({page}) => {
  await page.goto(base);
  await expect(page).toHaveURL(enHome);
  await expect(page.locator('html')).toHaveAttribute('data-lang', 'en');
  await page.goto(`${base}?lang=zh`);
  await expect(page).toHaveURL(zhHome);
  await expect(page.locator('html')).toHaveAttribute('data-lang', 'zh');
});

test('homepage uses the query model and three-backend content', async ({page}) => {
  await page.goto(enHome);
  await expect(page.getByRole('heading', {level: 1, name: 'SiftQuery'})).toBeVisible();
  await expect(page.locator('#compiler')).toContainText('Simple params in, safe SQL out');
  await expect(page.locator('#compiler .param-map-row')).toHaveCount(4);
  await expect(page.locator('#runtime')).toContainText('Useful for the first list');
  await expect(page.locator('.app-preview')).toBeVisible();
  await expect(page.locator('.version-pill')).toContainText('v0.3.0');

  // Interactive hero pipeline demo tabs
  await page.locator('[data-hero-demo] [data-demo-tab="scope"]').click();
  await expect(page.locator('[data-hero-demo] [data-demo-panel="scope"]')).toBeVisible();
  await expect(page.locator('[data-hero-demo] [data-demo-panel="filter"]')).toBeHidden();
  await page.locator('[data-hero-demo] [data-demo-tab="cursor"]').click();
  await expect(page.locator('[data-hero-demo] [data-demo-panel="cursor"]')).toBeVisible();

  // Interactive code workbench tabs
  await page.locator('[data-workbench] [data-tab="request"]').click();
  await expect(page.locator('[data-workbench] [data-panel="request"]')).toBeVisible();
  await expect(page.locator('[data-workbench] [data-panel="entity"]')).toBeHidden();
  await page.locator('[data-workbench] [data-tab="sql"]').click();
  await expect(page.locator('[data-workbench] [data-panel="sql"]')).toBeVisible();

  // Interactive runtime preview tabs
  await page.locator('[data-preview] [data-preview-tab="scope"]').click();
  await expect(page.locator('[data-preview] [data-preview-view="scope"]')).toBeVisible();
  await expect(page.locator('[data-preview] [data-preview-view="rows"]')).toBeHidden();
  await page.locator('[data-preview] [data-preview-tab="cursor"]').click();
  await expect(page.locator('[data-preview] [data-preview-view="cursor"]')).toBeVisible();
});

test('navigation opens the documentation catalog', async ({page}, info) => {
  await page.goto(enHome);
  if (info.project.name === 'mobile') {
    await page.getByRole('button', {name: 'Open menu'}).click();
    await page.getByRole('navigation', {name: 'Mobile navigation'}).getByRole('link', {name: 'Docs', exact: true}).click();
  } else {
    await page.getByRole('navigation', {name: 'Primary navigation'}).getByRole('link', {name: 'Docs', exact: true}).click();
  }
  await expect(page).toHaveURL(enDocs);
  await expect(page.getByRole('heading', {level: 1, name: 'From your first query to production'})).toBeVisible();
});

test('documentation renders source, contents, and adjacent pages', async ({page}, info) => {
  await page.goto(enOverview);
  await expect(page.getByRole('heading', {level: 1, name: 'Overview', exact: true})).toBeVisible();
  await expect(page.locator('.prose p').first()).toContainText('typed, parameter-driven, read-only query library');
  await expect(page.getByRole('link', {name: /View source/})).toBeVisible();
  if (info.project.name !== 'mobile') {
    await expect(page.getByRole('navigation', {name: 'On this page'}).first()).toBeVisible();
    await expect(page.locator('.prose h2 .heading-anchor').first()).toBeAttached();
  } else {
    await page.locator('.docs-nav-panel summary').click();
    await expect(page.getByRole('navigation', {name: 'Documentation'}).getByRole('link', {name: 'Installation', exact: true})).toBeVisible();
  }
  await expect(page.getByRole('navigation', {name: 'Adjacent pages'}).getByRole('link', {name: /Installation/})).toBeVisible();
});

test('documentation header stays available while reading', async ({page}) => {
  await page.goto(enQuickStart);
  await page.evaluate(() => window.scrollTo(0, 1400));
  await expect(page.locator('#site-header')).not.toHaveClass(/is-hidden/);
  await expect(page.getByRole('button', {name: 'Search', exact: true})).toBeVisible();
});

test('full-text search finds English body content and a Chinese result after switching', async ({page}) => {
  await page.goto(enHome);
  await page.getByRole('button', {name: 'Search', exact: true}).click();
  const dialog = page.getByRole('dialog', {name: 'Search docs'});
  await dialog.getByRole('searchbox').fill('SearchParams');
  await expect(dialog.locator('a[href*="/en/production/transport-and-cache/"]')).toBeVisible();
  await page.keyboard.press('Escape');
  await page.getByRole('link', {name: 'Switch to Chinese'}).click();
  await expect(page).toHaveURL(zhHome);
  await page.getByRole('button', {name: '搜索', exact: true}).click();
  await page.getByRole('searchbox').fill('注册额度');
  const result = page.locator('[data-search-results] a[href*="/zh/rust/server-capabilities/"]');
  await expect(result).toBeVisible();
  await expect(result).toHaveAttribute('href', `${base}zh/rust/server-capabilities/`);
  await result.click();
  await expect(page).toHaveURL(`${base}zh/rust/server-capabilities/`);
});

test('search shows an empty state', async ({page}) => {
  await page.goto(enHome);
  await page.getByRole('button', {name: 'Search', exact: true}).click();
  await page.getByRole('searchbox').fill('xyz-no-such-query-847291');
  await expect(page.getByText('No matching documentation.', {exact: true})).toBeVisible();
});

test('theme persists and language switcher links between /en and /zh sites', async ({page}) => {
  await page.goto(enHome);
  const root = page.locator('html');
  const before = await root.getAttribute('data-theme');
  await page.getByRole('button', {name: 'Toggle theme'}).click();
  await expect(root).not.toHaveAttribute('data-theme', before || '');
  await page.getByRole('link', {name: 'Switch to Chinese'}).click();
  await expect(page).toHaveURL(zhHome);
  await expect(root).toHaveAttribute('data-lang', 'zh');
  await expect(page.locator('.hero-statement')).toContainText('传入简单查询参数');
  await page.goto(zhQuickStart);
  await expect(root).toHaveAttribute('data-lang', 'zh');
  await page.getByRole('link', {name: 'Switch to English'}).click();
  await expect(page).toHaveURL(enQuickStart);
  await expect(root).toHaveAttribute('data-lang', 'en');
  await page.reload();
  await expect(root).not.toHaveAttribute('data-theme', before || '');
});

test('Chinese guides and the complete reference render', async ({page}) => {
  await page.goto(zhQuickStart);
  await expect(page.getByRole('heading', {level: 1, name: '快速开始', exact: true})).toBeVisible();
  await expect(page.locator('.prose')).toContainText('本例使用内存 SQLite');
  await page.goto(`${base}zh/start/installation/`);
  await expect(page.locator('.prose')).toContainText('Rust 1.95.0');
  await page.goto(`${base}zh/query/protocol/`);
  await expect(page.locator('.prose')).toContainText('查询预算');
  const sourceDisplay = await page.locator('.docs-source').evaluate(node => getComputedStyle(node).display);
  expect(sourceDisplay).toBe('inline-flex');
});

test('docs sidebar preserves scroll position across navigation', async ({page}, info) => {
  test.skip(info.project.name === 'mobile', 'Desktop sticky sidebar only');
  await page.setViewportSize({width: 1280, height: 640});
  await page.goto(`${base}en/backends/backend-selection/`);
  const sidebar = page.locator('#docs-sidebar');
  await sidebar.evaluate(node => { node.scrollTop = 260; });
  await sidebar.locator('a[href$="/en/backends/release/"]').click();
  await expect(page).toHaveURL(`${base}en/backends/release/`);
  const afterTop = await page.locator('#docs-sidebar').evaluate(node => node.scrollTop);
  expect(afterTop).toBeGreaterThan(100);
});

test('English guide links open the complete Chinese contract', async ({page}) => {
  await page.goto(`${base}en/query/protocol/`);
  await page.locator('.prose').getByRole('link', {name: 'complete Chinese contract'}).click();
  await expect(page).toHaveURL(`${base}zh/query/protocol/`);
  await expect(page.locator('html')).toHaveAttribute('data-lang', 'zh');
  await expect(page.getByRole('heading', {level: 1, name: '参数协议', exact: true})).toBeVisible();
});

test('Chinese anchors exist in static HTML without JavaScript', async ({browser}) => {
  const context = await browser.newContext({javaScriptEnabled: false});
  const page = await context.newPage();
  await page.goto(zhQuickStart);
  const ids = await page.locator('[id]').evaluateAll(nodes => nodes.map(node => node.id));
  expect(new Set(ids).size).toBe(ids.length);
  const links = await page.locator('.docs-toc a').evaluateAll(nodes => nodes.map(node => node.getAttribute('href')?.slice(1)));
  expect(links.length).toBeGreaterThan(0);
  for (const id of links) expect(ids).toContain(decodeURIComponent(id || ''));
  await context.close();
});

test('code copying copies the executable example', async ({page, context}) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto(enQuickStart);
  await page.locator('.prose pre').first().getByRole('button', {name: 'Copy', exact: true}).click();
  await expect(page.locator('.prose pre').first().getByRole('button', {name: 'Copied', exact: true})).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain('async fn main()');
});

test('layouts do not overflow horizontally', async ({page}) => {
  for (const url of [enHome, zhHome, enDocs, zhDocs, enOverview, enQuickStart, `${base}zh/query/protocol/`, `${base}zh/rust/api/`]) {
    await page.goto(url);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow).toBeLessThanOrEqual(1);
  }
});
