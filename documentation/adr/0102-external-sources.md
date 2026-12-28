# ADR 0102: External sources, copied or searched live

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

Editors want to use items that live in another system, such as products in a
PIM, in fields and articles. The other system may offer nothing but a readable
JSON API: no webhooks and nobody to run a script beside it. Operators want to
choose, per source, whether data is copied or searched live, and how often it is
refreshed.

[The research](../research/external-references.md) compares other CMSes. It
concludes that an external item should be an ordinary Seder record, so that
relations, usage lookup, deletion protection and `?expand=` keep working.

Three public copies of the Star Wars API show how much simple APIs differ:

| API | List | Search |
|---|---|---|
| `swapi.dev` | `{count, next, results}`, 10 per page, full items | `?search=`, same shape |
| `swapi.info` | A bare array with everything | None; the parameter is ignored |
| `swapi.tech` | `{next, results}`, only `uid`, `name` and `url` | `?name=`, a different shape |

## Options considered

### Option A: a script outside Seder writes through the API

- Benefits: Seder knows nothing about sources; any API can be handled.
- Costs and risks: somebody has to write, schedule and watch the script. Live
  search is impossible.

### Option B: sources declared in configuration, fetched by Seder

- Benefits: nothing else to run; one place for mode, frequency and field
  mapping; status visible in the admin.
- Costs and risks: a scheduler, run state and mapping to maintain. Unusual APIs
  still need a small adapter in front.

### Option C: connector plugins

- Benefits: any API, without an adapter.
- Costs and risks: a plugin runtime and its compatibility promises.

## Decision

Option B.

### Configuration

```yaml
sources:
  starships:
    type: starships                  # the collection that receives the items
    url: https://swapi.dev/api/starships/
    mode: sync                       # sync | live
    every: 24h                       # at least 1m
    items: results                   # where the list is; omit for a bare array
    next: next                       # where the next page's address is
    search: search                   # query parameter; required for live
    map:
      id: url
      title: name
      model: model
      starship_class: starship_class
```

`map` names a Seder field on the left and a path in the item on the right. A
path is a list of keys and array positions separated by dots, such as
`photo.url` or `images.0.src`. There are no expressions. `id` is required. An
unmapped value is never stored, so internal prices or codes cannot leak.

Start-up refuses a source whose type or fields do not exist, whose required
fields are not mapped, or whose `${NAME}` is unset.

### Authentication

`auth` is optional; `swapi.dev` needs none. A source uses one of:

```yaml
auth: { type: bearer, token: "${PIM_TOKEN}" }
auth: { type: header, name: X-API-Key, value: "${PIM_KEY}" }
auth: { type: query, name: api_key, value: "${PIM_KEY}" }
auth: { type: basic, username: "${PIM_USER}", password: "${PIM_PASSWORD}" }
auth:
  type: oauth2
  token_url: https://pim.example.com/oauth/token
  client_id: "${PIM_CLIENT_ID}"
  client_secret: "${PIM_CLIENT_SECRET}"
  username: "${PIM_USER}"            # optional, for servers that require a user
  password: "${PIM_PASSWORD}"
  scope: products.read               # optional, for servers that require one
```

- Secrets must be `${NAME}` references. A literal secret is refused, because
  this file usually lives in version control. A changed secret takes effect
  after a restart.
- `oauth2` uses the client credentials grant, or the password grant when a
  username is given. The access token stays in memory and is renewed before it
  expires, and once after a `401`. The client is identified in the header, as
  RFC 6749 requires servers to accept, and in the form if that is refused.
- `query` exists for APIs that accept nothing else. Such keys end up in the
  other server's logs. Seder removes them from its own logs and error messages.
- `401` and `403` fail the run with "the source refused the credentials". They
  are never read as an empty list, so a revoked key cannot withdraw a catalogue.

### Modes

- **`sync`** copies every item on each run.
- **`live`** sends the editor's search to the source through Seder. Choosing an
  item creates or updates its record. `every` refreshes only those records.

Content stores the same relation in both modes, so the mode can change without
touching articles. In neither mode does a public request reach the source.

An API that can list changes may declare `changed_since` with the name of its
query parameter. `every` then fetches changes and `full_every` (24 hours by
default) fetches everything.

### Records

- A table maps `(source, external id)` to the record ID. The ID is derived from the
  same pair, so a run interrupted after creating a record finds it again. A run
  compares the mapped values with the stored ones and writes only differences: an
  unchanged item causes no revision and no webhook, and a value changed by other
  means is put right.
- One source fills a collection, and only the source creates records in it. The
  collection cannot require approval or hold one record per language.
- Mapped fields belong to the source. They are read-only for every role in the
  admin and in the content API. Other fields stay editorial.
- New items are published. An update changes the mapped fields in both the
  published version and the draft; it never publishes an editor's other
  unfinished changes.
- An item missing from a complete run is withdrawn: it is unpublished and leaves
  the picker. It is not deleted, so editorial fields and references survive. If
  it returns, it is published again, unless an editor withdrew it. A record that
  an editor moved to the Trash is not created again.
- Before it withdraws anything, a run reads the whole source a second time. Only
  items absent from both readings are gone, because a list that changes while its
  pages are read can skip an item.

### Withdrawals are announced

Unpublishing a product empties its place in every article that uses it, so a
withdrawal is never silent:

- **Admin.** The dashboard shows a notice until somebody dismisses it: which
  items were withdrawn, with links. A record's page lists the drafts that use it.
- **Editor.** A field that references a withdrawn item says so in its label.
- **Email.** `notify: [address]` on the source sends one summary per run, not one
  message per item. It uses the existing mail settings; start-up refuses
  `notify` without them.
- **Machines.** The audit log records each withdrawal with the source as its
  actor, and the existing `record.unpublished` webhook fires.

A failed run, refused credentials and a run stopped for confirmation use the
same notice and email. A failure that repeats is emailed once, and once more
when the source recovers.

### Failures

- A failed or incomplete run withdraws nothing. It is repeated after an hour, or
  after `every` if that is shorter.
- A mapped path that no item has fails the run: the source probably renamed it.
- An item without a usable identifier stops withdrawals in that run, because it
  could be any of the missing ones.
- When more than a fifth of the known items disappear at once, nothing is
  withdrawn until an administrator confirms it in the admin. Updates from that
  run are kept.
- A required value that is absent or of the wrong type rejects that item and
  keeps the stored one. The run reports it.
- With several servers on one database, a lease lets one of them run a source.

### Requests

The address comes from configuration, so it may be on a private network.
Requests have a timeout, a response size limit and no redirects. `next` and item
addresses must have the same origin as `url`; otherwise a response could send
the credentials elsewhere. Credentials over plain HTTP are refused except to
loopback and private addresses. They never reach the browser or the logs. The
OAuth token address may have another origin, because the operator names it.

### Tools

- `seder source preview <name>` fetches one page, lists the available paths and
  shows the mapped result. It writes nothing.
- `seder source sync <name>` runs a source now.
- The admin shows each source's last run, counts and errors, with a
  "Synchronise now" button.

### Example

`examples/external-source/` holds a Star Wars configuration with starships from
`swapi.dev`, and a handbook page walks through it. It is opt-in: the default
configuration must not contact a third party. Tests use recorded responses,
because a volunteer-run API may be slow, change or disappear.

## Consequences

- Any JSON API with a list works without code if its items hold what is needed.
  One like `swapi.tech`, whose list carries only names, copies only names; more
  needs an adapter.
- Values arrive as the source sends them. `swapi.dev` sends the length of a ship
  as `"1,600"`, which maps to a text field and not to a number.
- Images stay addresses at the source; they are not imported into media.
- Volatile values such as price and stock should not be mapped. Sites ask the
  source for them.
- Synced changes and withdrawals reach published pages without review. Sites must
  cope with a reference whose target is not public, as they must today.
- Updating the published version and the draft separately needs a new storage
  operation in both databases.
- The first version accepts `mode: sync` only, without `search`, `changed_since`,
  `full_every` and `oauth2`. `oauth2` followed next, because the first real source
  needs it.
- Build order: `sync` with every `auth` type except `oauth2`, withdrawals and
  their notices, the example, `live`, then `oauth2` unless the first real source
  needs it sooner.

## Not included

- Products inside rich text, which needs its own decision on record references.
- Translated source fields, writing back to the source, webhooks from the source
  and value transformations.
