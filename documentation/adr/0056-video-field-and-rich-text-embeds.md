# ADR 0056: Video field and rich text embeds

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

Editors want to paste a link and see the video, post or map it points to,
as in Bolt's oEmbed-backed `embed` field. Seder has no embed type, and a
plain `url` field leaves every theme to guess how to render a link.
`seder-aze.24.9` requires an explicit provider policy, fetch limits,
caching, safe output, rejection of unsupported URLs and arbitrary markup,
and one validated representation for preview and publication.

Editor experience matters: a pasted link should show the title and a
thumbnail before saving. A field that embeds anything is hard to render
and to validate, so the field is limited to video; rich text, where a
paragraph-level embed is natural, also allows posts and maps.

## Options considered

### Provider allowlist with URL patterns and no fetching

- Benefits: no outbound requests and no third-party markup.
- Costs and risks: no title or thumbnail for editors; a pattern per URL
  form.

### oEmbed from allowlisted provider endpoints

- Benefits: the editor sees the provider's title, author and thumbnail;
  one protocol covers most providers. Bolt, WordPress and Drupal use it.
- Costs and risks: outbound HTTPS at edit time; provider HTML often
  includes scripts.

### Accept pasted embed codes

- Benefits: any provider works.
- Costs and risks: arbitrary markup is exactly what must be rejected.

## Decision

Use oEmbed, but only from a fixed allowlist of providers, and never store
or render provider HTML.

**Providers.** Each entry has URL patterns, a fixed oEmbed endpoint and a
fixed player URL template:

- video: YouTube, Vimeo and Dailymotion;
- posts (rich text only): Bluesky and X. Mastodon needs a configured list
  of instances and is left for later;
- maps (rich text only): Google Maps place, search, coordinate and embed
  links and OpenStreetMap links. These have no oEmbed; the link is parsed
  and no request is made. Shortened `maps.app.goo.gl` links would need a
  redirect lookup and are rejected.

The server requests a provider's endpoint with a canonical link built from
the parsed video ID, so it never requests an address supplied by an editor.

**Fetching.** The admin calls an authenticated Seder endpoint when a link
is pasted; the server requests the oEmbed endpoint with a 5-second timeout,
a 64 KB response limit and no redirects. API writes may send a bare link,
which is normalised to provider, ID and link without fetching.
The result is part of the stored value, so preview, publication and
GraphQL read it without contacting the provider. Saving again refreshes
it; a failed fetch keeps the link and reports the provider error.

**Stored value.** The same JSON in the `video` field and the rich text
`embed` node:

```json
{"provider": "youtube", "url": "https://youtu.be/…",
 "id": "…", "title": "…", "author": "…", "thumbnail": "https://…",
 "width": 1280, "height": 720, "caption": "…"}
```

Posts also store `text`: oEmbed returns a post's text only inside its HTML,
so the server extracts the plain text and discards the markup.
`provider`, `url` and `id` are validated against the allowlist on every
write; fetched text is length-limited plain text; `caption` is the
editor's own text and is translated with its field.

**Output.** Players load on click. The renderer outputs a link to the
video with its thumbnail, title and a play label, so the page works
without scripts; the default theme's script replaces it on click with a
player built from the provider's template and `id`: an `<iframe>` with a
fixed origin (`youtube-nocookie.com` for YouTube, Vimeo with `dnt=1`) and
the stored aspect ratio. The thumbnail is loaded from the provider's image
host, which is the only request to the provider before a click. Posts render as a blockquote with the fetched text, author
and a link; the provider's script is not loaded. Maps load on click like
videos, from an embed address derived from the parsed link. Themes may use
the structured value instead.

**Fields.** `type: video` stores one video value. Rich text gains an
`embed` block node accepting every provider kind.

**Dependency.** An HTTP client with TLS is needed; `ureq` with `rustls`
and the `ring` provider is the smallest option that fits the synchronous,
bounded requests.

**Stored post and map values.** A post stores its provider, canonical
link, author and text; a map stores its provider and the pasted link, from
which the embed address is derived on every render.

## Consequences

- Editors see what they embedded before saving, and published pages make
  no request to a provider until a reader loads the player.
- Adding a provider is a reviewed code change.
- Instagram and Facebook need Meta's terms and rate limits (tokenless
  oEmbed is limited per hour) and are left out until requested.
- Fetched metadata can go stale; saving refreshes it.
- A location field with geocoding is separate work (`seder-aze.24.22`).

Posts render without the provider's script. A theme that wants the
provider's own presentation can build it from the stored link.
