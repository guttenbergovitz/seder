# ADR 0084: Optional OpenID Connect single sign-on

- **Status:** Accepted
- **Date:** 2026-12-16

## Context

Seder supports persisted user accounts, revocable sessions, personal API tokens,
and custom role matrices (ADRs 0017, 0066, 0078). Organisations that already run
a central identity provider (Keycloak, Authentik, Google Workspace, Entra ID)
cannot sign editors in with it, so every editor needs a separate local password.

Self-service password reset and TOTP two-factor authentication are also wanted.
They are deliberately left out of this decision and will be recorded in their
own ADR. Single sign-on delegates second-factor checks to the identity provider,
so it can ship without them.

## Options considered

### Option A: Keep local username and password authentication only

- Benefits: Minimal authentication surface and no external identity dependency.
- Costs and risks: Blocks adoption in teams that centralise sign-in, and keeps a
  second password per editor.

### Option B: Opt-in OpenID Connect (Authorization Code with PKCE)

- Benefits:
  - Standard protocol supported by the common identity providers.
  - Off unless `OIDC_*` variables are set, so local development and existing
    installations are unchanged.
  - Local accounts and `seder reset-admin` remain available as break-glass
    access, so an unreachable provider cannot lock out every administrator.
- Costs and risks:
  - Adds security-critical code: state, nonce and PKCE checks, and ID token
    verification (signature, `iss`, `aud`, `exp`, `nonce`).
  - Verifying tokens by hand is error-prone. The implementation should use a
    maintained crate (`openidconnect` is the first candidate) rather than
    custom cryptography.
  - A new dependency needs review of its HTTP client. `ureq` is already in the
    tree for S3 and should be reused if the crate supports it.

## Decision

Adopt Option B.

1. **Configuration:** `OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`,
   and `OIDC_REDIRECT_URL` are required together, and a partial set stops the
   start, as with `ADMIN_USERNAME` and `ADMIN_PASSWORD`. Issuer and redirect URLs
   must use `https`; plain `http` is accepted only for `localhost`, `127.0.0.1`
   and `[::1]`. `OIDC_AUTO_PROVISION` (`true` or `false`, default `false`) enables
   account creation, and `OIDC_DEFAULT_ROLE` names the role such accounts receive.
   `OIDC_DEFAULT_ROLE` is required when auto-provisioning is on and must not be
   `admin`.
2. **Flow:** Authorization Code with PKCE (S256), a random `state` and `nonce`
   stored server-side with a short expiry, and ID token verification by the
   library. The login page shows a "Sign in with SSO" button only when OIDC is
   configured.
3. **Account mapping:** an identity is linked by its verified email
   (`email_verified` must be `true`) and stored with the provider `sub` in a new
   `user_identities` table in SQLite and PostgreSQL. A `sub` alone never matches
   an account. Accounts carry an optional `email`, set by an administrator in
   Settings → Users & access. Matching compares the trimmed, lower-cased address
   exactly. Once linked, the identity signs in without the email being re-read.
4. **Provisioning:** automatic account creation is off by default. When enabled,
   new accounts receive `OIDC_DEFAULT_ROLE`. A provider claim never grants the
   built-in `admin` role.
5. **Break-glass:** local password login and `seder reset-admin` keep working
   while OIDC is enabled.
6. **Audit and rate limiting:** each successful and failed SSO sign-in writes an
   audit event (`oidc_login`, `oidc_login_failed`), and failures share the login
   rate limiter.

## Implementation notes

- The `openidconnect` crate (4.1, `ureq` feature) performs discovery, code
  exchange and ID token verification. The HTTP client is `ureq` 2.x, which
  the crate depends on, so the tree gains a second `ureq` major next to the
  existing 3.x used for S3. Redirects are disabled on the provider client.
- Discovery and signing keys are fetched on every sign-in, so provider key
  rotation needs no restart. This costs two requests per sign-in, which is
  acceptable for an interactive login.
- Pending sign-ins (`state`, `nonce`, PKCE verifier) are held in process memory
  for 10 minutes, capped at 1,000 entries. Multiple instances behind one load
  balancer need sticky routing or a shared store; this is not supported yet.
- Provider errors are written to the server log. The browser receives a
  generic message, so provider detail does not leak to the login page.

## Consequences

- OIDC is opt-in. With no `OIDC_*` variables the behaviour is unchanged.
- The login page shows "Sign in with SSO" only when OIDC is configured. Local
  passwords stay available.
- The mock-provider tests must cover a bad signature, wrong `nonce`, expired
  token, wrong `aud`, a missing `state`, and an unverified email.
- Password reset (SMTP) and TOTP two-factor authentication are follow-up work
  under their own ADR. Beads tracks them as a separate issue.
- The dependency choice and its HTTP client are confirmed during implementation
  and recorded in the changelog.
