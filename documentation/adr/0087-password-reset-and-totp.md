# ADR 0087: Password reset by e-mail, and TOTP sign-in

- **Status:** Accepted. Password reset and TOTP are both built.
- **Date:** 2026-12-17

## Context

Local accounts have one recovery path: the operator runs `seder reset-admin` with
`RECOVERY_PASSWORD`. A user who forgets a password needs the operator, and an operator
who has no shell access has no path at all. Seder already has SMTP (`SMTP_*`) for form
notifications, and OIDC sign-in (ADR 0084) for organisations that run their own identity
provider.

## Decision

### Password reset

- A user asks for a reset by username or e-mail on `/admin/password/forgot`. The page
  always gives the same answer, so it does not reveal which accounts exist.
- Only active accounts with an e-mail address get a link. The link points at
  `PUBLIC_BASE_URL` (new), not at the request's host.
- The token is 32 random bytes, sent once, and stored only as a SHA-256 digest. It
  expires after 30 minutes and works once. A new request revokes earlier unused tokens
  for that account.
- Completing the reset sets the password with the same policy as other changes
  (`MIN_PASSWORD_LEN`) and revokes every session for the account.
- Requests are rate limited by client address and by account, with the same limiter
  and window as sign-in.
- The feature is off unless both SMTP and `PUBLIC_BASE_URL` are set. Without them the
  forgot-password link is hidden and the operator recovery path stays the only one.

### TOTP

- Enrolment from the account page: a secret is generated, shown as a QR code and text,
  and confirmed with one code before it takes effect.
- Secrets are stored encrypted with a key from the environment. Recovery codes are
  shown once and stored as digests.
- Sign-in asks for a code after the password. Failed codes count against the same
  limiter as failed passwords.
- An operator clears a user's TOTP with `seder reset-totp <username>`, on the server, like
  `reset-admin`. A UI control was left out: clearing it from the admin would let one
  compromised administrator bypass another's second factor silently.
- Secrets are sealed with AES-256-GCM under `TOTP_ENCRYPTION_KEY`, 32 bytes as 64 hex
  characters. Without the key, enrolment is refused and existing confirmed accounts cannot
  pass the authenticator step (recovery codes still work).

## Consequences

- A new table, `password_resets`, in SQLite and PostgreSQL. Rows hold digests only.
- Operators who want reset must set `PUBLIC_BASE_URL`. This is one more variable.
- Mail delivery failures do not reveal themselves to the requester. They are logged.
- The reset link travels by e-mail. Anyone who reads that mailbox can reset the account.
  Users with a shared mailbox should not have Seder accounts tied to it.

## Out of scope

- Reset by SMS or by security questions.
- Passwordless sign-in.
- Changing the e-mail address of an account from the reset page.

## Implementation slices

1. Password reset: storage, mailer message, forgot and reset pages, rate limits, tests, docs.
2. TOTP enrolment and sign-in, recovery codes, operator clear, tests, docs.
