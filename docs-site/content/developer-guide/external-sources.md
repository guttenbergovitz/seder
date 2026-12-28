+++
title = "External sources"
description = "Copy items from a PIM, a shop or any JSON API into a collection: field mapping, authentication, schedule, withdrawals and a Star Wars example."
weight = 6
+++

A source copies the items of another system into a collection. Editors then use a product or a
starship like any other record: they pick it in a relation field or place it as a
[card in rich text](@/developer-guide/rich-text-and-embeds.md#record-cards), and the API expands
it with `?expand=`. The other system needs nothing but a JSON API that lists its items. Seder asks; it
does not wait to be told.

## Try it with Star Wars

`examples/external-source/contenttypes.yaml` copies the starships of the public
[swapi.dev](https://swapi.dev) API. The important part is this:

```yaml
sources:
  swapi-starships:
    type: starships
    url: https://swapi.dev/api/starships/
    every: 24h
    items: results
    next: next
    map:
      id: url
      title: name
      model: model
      starship_class: starship_class
```

See what the API offers and how it would be mapped. This stores nothing:

```sh
export SCHEMA_PATH=examples/external-source/contenttypes.yaml DATABASE_URL=./data/starships.db
seder source preview swapi-starships
```

```text
Paths in the first item:
  name = "CR90 corvette"  -> title
  model = "CR90 corvette"  -> model
  manufacturer = "Corellian Engineering Corporation"
  …
```

Then copy the items, or start the server, which does it by itself:

```sh
seder source sync swapi-starships
```

## Configuration

| Key | Required | Rule |
| --- | --- | --- |
| `type` | yes | The collection that receives the items. One source per collection. It cannot require approval or hold one record per language. |
| `url` | yes | The address of the list, `http` or `https`. |
| `every` | yes | How often the source is read: `10m`, `24h`, `7d`. At least a minute. |
| `map` | yes | Which value goes to which field. See below. |
| `items` | no | Where the list is in the answer. Leave it out when the answer is the list. |
| `next` | no | Where the address of the next page is. Leave it out for a single page. |
| `auth` | no | How Seder signs in. See below. |
| `notify` | no | Email addresses told about withdrawals and failures. Needs `SMTP_HOST`. |
| `mode` | no | `sync`, the only mode so far. |

Startup refuses a source that names an unknown field, leaves a required field unmapped or uses
an unset variable. The name of a source identifies its records, so keep it: a renamed source
creates its records again.

### Mapping

The left side of `map` is a Seder field and the right side is a path in the item. A path lists
keys and array positions separated by dots, such as `images.0.src`.

- `id` is required. It is the item's identifier in the other system and has to stay the same.
- Only mapped values are stored. An internal price that is not in `map` never reaches Seder.
- Values are stored as they arrive. A number or a boolean becomes text in a text field;
  nothing else is converted. Swapi sends the length `"1,600"`, which fits a text field only.
- Text, number, date, boolean, select, address and JSON fields can be mapped. Images stay
  addresses in the other system.
- Do not map prices or stock. They change between two runs; ask the other system for them.

Mapped fields are read-only in Seder, for administrators and API clients too. The other fields
of the collection belong to the editors, and no run touches them. Only the source creates
records in its collection.

### Authentication

Each source has its own `auth`, so a PIM can use OAuth 2 while a shop uses an API key. Choose one
method for each source:

| `type` | Use it when the API expects |
| --- | --- |
| no `auth` | Nothing. The API is public. |
| `bearer` | A fixed token in the `Authorization` header. |
| `header` | A key in a header of its own, such as `X-API-Key`. |
| `query` | A key in the address. The key ends up in the other server's logs, so use it only if the API accepts nothing else. |
| `basic` | A user name and password (HTTP Basic). |
| `oauth2` | A token that Seder must request and renew. Available in releases after 0.63.0. |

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
  username: "${PIM_USER}"          # only if the server requires a user
  password: "${PIM_PASSWORD}"
  scope: products.read             # only if the server requires one
```

Credentials are always environment variables: a literal one is refused, because this file usually
lives in version control. Restart Seder after changing them. Credentials are sent only over
`https`, or over `http` to a private address, and only to the host in `url`. With `oauth2`, the
client's and the user's credentials go to `token_url`, and only the access token goes to `url`.

With `oauth2`, Seder gets an access token from `token_url`, which may be on another host. It uses
the client credentials grant, or the password grant when you set `username` and `password`. The
token stays in memory for one run. Seder gets a new one before it expires, and once if the source
answers `401`. It identifies the client in the `Authorization` header, and tries again with
`client_id` and `client_secret` in the form if the server refuses that.

If the run reports that the token address issued no token, look at the code after the status:
`invalid_client` means a wrong client ID or secret, `invalid_grant` a wrong user name or password,
and `invalid_scope` a wrong or missing `scope`.

Seder does not support OAuth 2 sign-in that needs a person in a browser (the authorisation code
grant), client certificates (mTLS), signed requests such as HMAC or AWS signatures, or two methods
at once, such as a token together with an API key.

## What a run does

1. It reads every page. If one fails, the run stops and nothing changes.
2. New items become published records.
3. Changed values go to the published version and to the draft. An editor's other unfinished
   changes stay in the draft.
4. Items missing from two complete readings are withdrawn.

An unchanged item gets no revision and no webhook. An item without a required value, or with one
the field refuses, is rejected: its record keeps the stored values and the run reports it. A
failed run is repeated after an hour, or after `every` if that is shorter. With several servers on
one database, one of them reads a source at a time.

The first run of a large catalogue takes longest. On a laptop, 20,000 products took 22 seconds
with SQLite, and later runs under a second.

## When an item disappears

Seder unpublishes its record. The record is not deleted, so your own fields and the references in
articles survive, and it is published again if the item returns. A record that an editor
unpublished or deleted stays that way.

Withdrawals are always announced:

- the **dashboard** lists each withdrawn record until somebody dismisses it, and the record's page
  lists the drafts that use it;
- a **relation field** that points at it shows "Withdrawn:" before its name, and the picker stops
  offering it;
- **`notify`** addresses get one email per run;
- the **audit log** and the `record.unpublished` [webhook](@/developer-guide/webhooks.md) record it.

If more than a fifth of the items disappear at once, Seder suspects the source and withdraws
nothing. An administrator checks the list in **Settings → External sources** and confirms, or runs
`seder source sync <name> --confirm-withdrawals`.

Your site should cope with a reference whose target is not public. The API leaves it out of
`?expand=`.

## Watching sources

**Settings → External sources** shows administrators the last run of each source, its counts, its
errors and a button to run it now. The same numbers are in the log. When a source fails, the
content in Seder stays as it was.
