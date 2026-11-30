import {groups, pages} from '../scripts/catalog.mjs';
import {siteVersion} from '../.generated/version';
import type {Lang} from './i18n';

export {groups, pages, siteVersion};
export type DocGroup = (typeof groups)[number];
export type DocPage = (typeof pages)[number];

export const href = (lang: Lang, slug = '') => {
  const root = import.meta.env.BASE_URL.replace(/\/$/, '');
  const prefix = lang === 'zh' ? '/zh' : '';
  return `${root}${prefix}/${slug ? `${slug}/` : ''}`;
};

export const groupedPages = groups.map(group => ({
  ...group,
  pages: pages.filter(page => page.group === group.id),
}));

export function neighbors(slug: string) {
  const index = pages.findIndex(page => page.slug === slug);
  return {
    previous: index > 0 ? pages[index - 1] : undefined,
    next: index >= 0 && index < pages.length - 1 ? pages[index + 1] : undefined,
  };
}
