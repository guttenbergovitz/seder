# Findings: old addresses after a slug change

Scope: how other systems keep a link working after an editor changes the slug
of a published page. Read in December 2026; each statement comes from the
linked page.

| System | Old slug kept | Who redirects | Notes |
| --- | --- | --- | --- |
| [WordPress](https://developer.wordpress.org/reference/functions/wp_check_for_changed_slugs/) | Automatically, for published posts of non-hierarchical types | The site, [with 301 and only where it would answer 404](https://developer.wordpress.org/reference/functions/wp_old_slug_redirect/) | A post that returns to an old slug removes it from its history. |
| [Prismic](https://community.prismic.io/t/updating-blog-urls-without-losing-seo/7141) | Automatically | The frontend: a query by an old UID returns the document, and the site compares the UIDs | The [list of old UIDs cannot be read](https://community.prismic.io/t/access-old-uid-of-a-document-in-gatsby/4655), which is a problem for static sites. |
| [TYPO3](https://docs.typo3.org/typo3cms/extensions/core/Changelog/10.1/Feature-89115-Auto-createRedirectsOnSlugChanges.html) | Automatically, as a redirect record | The site, with 307 by default | No expiry by default. The editor can take the redirect back. |
| [Craft with Retour](https://nystudio107.com/docs/retour/configuring.html) | Automatically, as a redirect record | The site | A plugin. |
| [Payload](https://payloadcms.com/docs/plugins/redirects) | No, editors add redirects | The frontend | A redirect may point to a document instead of an address. |
| [Sanity](https://www.sanity.io/docs/developer-guides/managing-redirects-with-sanity) | No, but a function can watch for changes | The frontend | A `redirect` document with two addresses. |

## What follows for Seder

- Systems that render the site keep old slugs without asking the editor. Of
  the headless systems above, only Prismic does.
- WordPress and Prismic tie the old slug to the document, not to the next
  address. Several renames then need no chain, and no loop can appear.
- A headless system cannot redirect the visitor. It can answer for an old slug,
  and it can list old slugs for sites that are built in advance. Prismic has
  only the first.
- 301 is common where the CMS renders the site. A cached permanent redirect
  is hard to take back when another page takes over the slug.
