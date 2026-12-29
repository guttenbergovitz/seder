# Findings: expiry and rights of API tokens

Scope: how other systems limit a token that a program uses. Read in December
2026; each statement comes from the linked page.

| System | Expiry | Rights | Belongs to |
| --- | --- | --- | --- |
| [Strapi, API tokens](https://docs.strapi.io/cms/features/api-tokens) | 7, 30 or 90 days, or unlimited | Read-only, full access or custom | No user account needed |
| [Strapi, admin tokens](https://docs.strapi.io/cms/features/admin-tokens) | The same choices | A subset of the owner's; a right that the owner loses is removed from the token | A user |
| [Sanity, robot tokens](https://www.sanity.io/docs/content-lake/http-auth) | 30, 60 or 90 days, or a date; none by default | The roles given at creation; they cannot be changed later | Not stated |
| [Contentful, management tokens](https://www.contentful.com/developers/docs/references/content-management-api/access-tokens/) | Optional lifetime; none by default | Scopes: read, or manage | A user |
| [Directus, static tokens](https://directus.com/docs/guides/auth/tokens-cookies) | None | All rights of the user | A user, one token each |
| [GitHub, fine-grained tokens](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) | Optional; an organisation can set a maximum | Selected permissions, never more than the owner has | A user |

## What follows for Seder

- Seder is today where Directus is: a token has every right of its owner and
  no end.
- Where a token belongs to a user, its rights are a subset of that user's, and
  they shrink when the user's do. GitHub and Strapi admin tokens work this way.
- Sanity reuses its roles for tokens instead of a second list of permissions.
  Seder already has roles with rights per content type, record and field.
- Every system above except Directus offers an expiry. All of them also allow a
  token without one.
