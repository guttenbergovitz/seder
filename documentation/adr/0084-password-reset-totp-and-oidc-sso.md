# ADR 0084: Self-service password reset, TOTP 2FA, and optional OIDC SSO

- **Status:** Proposed
- **Date:** 2026-12-16

## Context

Seder supports persisted user accounts, revocable sessions, personal API tokens,
and custom role matrices (ADRs 0017, 0066, 0078), as well as pure-Rust SMTP
delivery (`lettre`, ADR 0010). However, account recovery still requires shell
access (`seder reset-admin`), accounts have no second-factor authentication, and
organisations running centralised identity providers (Keycloak, Authentik,
Google Workspace, Entra ID) cannot use single sign-on.

## Options considered

### Option A: Keep local username/password authentication only

- Benefits: Minimal auth surface and zero external identity dependencies.
- Costs and risks: Blocks adoption in teams that require MFA or SSO for
  editorial back-offices, and burdens operators with manual password resets.

### Option B: Phased additions — SMTP password reset, TOTP 2FA, and optional OIDC SSO

- Benefits:
  - Reuses the existing pure-Rust SMTP mailer for time-limited, single-use
    password reset links (hashed tokens in SQLite/PostgreSQL).
  - Adds standards-based RFC 6238 TOTP 2FA with one-time recovery codes
    managed under **My account** (`/admin/account`), with optional
    instance-wide enforcement for administrators.
  - Adds opt-in OpenID Connect (Authorization Code + PKCE) configured via
    environment variables (`OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`,
    `OIDC_CLIENT_SECRET`, optional group-to-role mapping) while keeping local
    accounts and `seder reset-admin` available as break-glass recovery.
- Costs and risks:
  - Expands the authentication state machine and requires careful CSRF, state,
    nonce, and token-expiry handling.
  - Adds a small, audited dependency surface (or pure-Rust HMAC-SHA1/TOTP and
    JWKS verification).

## Decision

Adopt Option B in three incremental slices, maintaining SQLite and PostgreSQL
storage parity throughout:

1. **Slice 1 — Self-service password reset:** add `password_reset_tokens`
   (storing SHA-256 token hashes with 30-minute expiry and single-use
   consumption), `/admin/forgot-password`, and `/admin/reset-password/{token}`
   gated on SMTP being configured. Responses never leak whether an account
   exists.
2. **Slice 2 — TOTP 2FA:** add optional TOTP enrolment in **My account**
   (QR SVG + manual secret + hashed recovery codes), second-step login
   verification, and administrator reset capability in **Users & access**.
3. **Slice 3 — Optional OIDC SSO:** add opt-in OIDC login button on
   `/admin/login` when `OIDC_*` variables are configured, linking external
   `sub` identities in `user_identities` and mapping configured claims to Seder
   roles while preserving local admin break-glass access.

## Consequences

- Each slice is strictly opt-in and preserves zero-external-dependency local
  development out of the box.
- All three flows emit audit log events (`password_reset_request`,
  `password_reset_complete`, `totp_enabled`, `totp_disabled`, `oidc_login`).
- Password reset and TOTP verification endpoints must share the login rate
  limiter to prevent enumeration and brute-force attacks.
