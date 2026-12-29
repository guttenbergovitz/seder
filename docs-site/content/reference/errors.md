+++
title = "Errors"
description = "How the REST API reports errors: the problem document format, the status codes it uses, and what each one means."
weight = 2
+++

Every error from the REST API uses one format, based on RFC 9457 (Problem Details). The
response has `Content-Type: application/problem+json`.

```json
{
  "type": "about:blank",
  "title": "Validation failed",
  "status": 422,
  "detail": "Validation failed",
  "errors": [
    { "path": "title", "message": "required field missing" }
  ]
}
```

| Member | Meaning |
| --- | --- |
| `type` | Always `about:blank`. Branch on `status` and `title`. |
| `title` | A short summary of the error. |
| `status` | The HTTP status, repeated in the body. |
| `detail` | A human-readable explanation. Its wording may change, so do not parse it. |
| `errors` | Present on validation failures. A list of `{path, message}`, where `path` locates the field, for example `sections[2].body`. |

Do not match on the wording of `detail` or `errors[].message`. The `status` and the
presence of `errors` are stable.

## Status codes

| Status | When |
| --- | --- |
| `200 OK` | A read, update, publish, unpublish or restore succeeded. |
| `201 Created` | A record or a form submission was stored. |
| `202 Accepted` | A form submission was discarded because the honeypot field was filled. The body looks like success: `{"accepted": true}`. |
| `204 No Content` | A delete, or a translation removal, succeeded. |
| `304 Not Modified` | `If-None-Match` matched the current ETag. |
| `400 Bad Request` | The query is invalid: a malformed predicate, an unknown sort field or operator. Title: `Invalid query`. |
| `401 Unauthorized` | A token is required and is missing, invalid, revoked or expired. Detail: `A valid user API bearer token is required.`, or `The supplied bearer token has expired.` |
| `403 Forbidden` | The token is valid, but its owner's role, or the role the token is limited to, does not allow the action on this type or record. |
| `404 Not Found` | The type, record, slug, form or revision does not exist. Also returned for an unpublished record when the caller cannot read drafts. |
| `409 Conflict` | The supplied revision does not match the current one (title: `Revision conflict`). Also returned when a record cannot be trashed because another live record still references it. |
| `422 Unprocessable Entity` | Validation failed. Title: `Validation failed`, with `errors`. |
| `429 Too Many Requests` | One client sent more than 10 submissions to the same form within 60 seconds. |

The admin interface and the REST API share one validator, so a `422` lists the same
messages the editor shows.

## Concurrency

An update may carry the revision it was based on, either as `expected_revision` in the
body or as `If-Match` in the header. A mismatch returns `409`. Read the record again,
then retry with the revision you read. See [REST API: writing records](@/developer-guide/rest-api.md#writing-records).

## GraphQL

GraphQL reports errors in the standard `errors` array of the response, with a message
for each. A write without a valid token returns the message `Bearer token with content
write access required`.
