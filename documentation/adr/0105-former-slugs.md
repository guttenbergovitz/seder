# ADR 0105: Former slugs keep leading to their record

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

[ADR 0070](0070-slug-uniqueness-and-lookup.md) resolves a public record by its
type, slug and language. When an editor changes the slug of a published page,
the old one answers `404` from the next publication on. Links on other sites, in
newsletters and in search results break, and nothing warns the editor.

Seder does not know the addresses of a site, only slugs. It therefore cannot
redirect a visitor. It can tell the site which record an old slug belonged to.

The [research](../research/slug-redirects.md) compares other systems.

## Options considered

### Option A: remember former slugs automatically

- Benefits: every change is covered, also changes over the API; an old slug
  points to a record, so there are no chains and no loops.
- Costs and risks: a new table in both databases; covers slugs only.

### Option B: a collection of redirects that editors fill

- Benefits: needs no code, and covers any address.
- Costs and risks: works only when somebody remembers. That is today's state,
  since a site can already declare such a collection.

### Option C: create redirects between addresses

- Benefits: the frontend gets a finished pair of addresses.
- Costs and risks: Seder would have to know how each site builds its
  addresses. Pairs form chains and loops that need repair.

## Decision

Option A. It needs no setting, because it only changes what used to be a `404`.

**What is remembered.** When a published slug stops being published, because
the record was published with another slug or was unpublished, Seder stores it
with the record in the same transaction. The key is the one of slug uniqueness:
type, field, language and value. Slugs that were only ever in a draft are not
stored.

**A live slug always wins.** A former slug is not reserved: another record may
take it. When any record publishes it, the former entry is removed. A record
that returns to its earlier slug therefore loses that entry too. If two
records had the same slug one after the other, it leads to the later one.

**Reading one record.** For a former slug whose record is public,
`GET /api/v1/content/{type}/by-slug/{old}` answers `307` with the current
address of the same endpoint in `Location`, and keeps the query parameters.
`fetch` follows it without any change in the frontend. A site that wants a real
redirect for its visitors checks one value:

```js
const response = await fetch(`${api}/content/pages/by-slug/${slug}`);
const page = await response.json();
if (response.redirected) return redirect(301, `/${page.data.slug}`);
```

The status is temporary because the slug may be taken over later. The site
decides how permanent its own redirect is. GraphQL has no redirects, so
`getDocumentBySlug` returns the record, and the site compares its slug with the
one it asked for.

**Reading the list.** Sites that are built in advance need all pairs at once:

```
GET /api/v1/redirects?type=pages&locale=de
```

```json
{ "items": [
  { "type": "pages", "id": "9f2c…", "locale": "de", "from": "preise", "to": "preisliste" }
], "meta": { "limit": 100, "offset": 0, "count": 1, "has_next": false } }
```

It lists only records that are public now, with their current slug, and has an
`ETag` like other lists.

**Records that are not public.** A former slug of an unpublished or trashed
record answers `404`, exactly like an unknown one. It works again after the
record is published. The same holds for a single language: a former German slug
needs a published German slug to lead to. Permanent deletion removes the entries.

**Editor.** Below the slug of a published record the editor sees that the
current address will keep leading to this page after a change. The record
lists its former slugs, and a person who may publish can remove one, for
example after a typing mistake. The removal is recorded in the audit log.

**Storage.** Triggers on the table of slug claims write the history, in SQLite
and PostgreSQL alike. Every way a slug can change passes that table: the admin,
the API, schedules, imports, external sources and migrations.

## Consequences

- Sites that read by slug serve old addresses right after the upgrade, without
  a change. Until they redirect, one page has two addresses. The canonical
  address of the page should use the record's current slug.
- A site that relied on `404` for a changed slug sees a page instead.
- History starts with the upgrade. Earlier changes are not reconstructed.
- When a site puts the slug of a parent or category in an address, it resolves
  that part itself, in the same way.
- Renaming a slug field with `seder migrate` also renames it in the history.
  The database refuses an entry without a record, and `seder verify` runs the
  foreign key check of SQLite.
- Each environment has its own history. Promotion publishes on the target, which
  then records the change there.

## Not included

- Redirects between arbitrary addresses, such as those of a previous website. A
  collection with an old address and a relation already covers them.
- An expiry date for former slugs.
- Writing redirect files for a particular host or site generator.
