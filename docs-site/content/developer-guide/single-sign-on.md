+++
title = "Single sign-on (OpenID Connect)"
description = "Connect Seder to an OpenID Connect provider, how accounts are matched and created, and how to keep local access safe."
weight = 9
+++

Seder can sign people in through an OpenID Connect (OIDC) provider such as Google
Workspace, Microsoft Entra ID, Keycloak or Authentik. It is optional and off by
default. Local passwords keep working alongside it, so an outage at your provider
cannot lock you out of the administration.

Seder supports one provider per instance. Authentication follows the
authorisation code flow with PKCE. It checks `state` and `nonce` and verifies the
ID token's signature, issuer, audience and expiry using the
[`openidconnect`](https://crates.io/crates/openidconnect) crate. Seder does not
implement any of that cryptography itself.

## 1. Register Seder with your provider

Create an OAuth client for a confidential web application, then set:

- **Redirect URI:** `https://cms.example.com/admin/oidc/callback` (use your own
  public address).
- **Scopes:** `openid` and `email`. Seder requests both. `profile` is not needed.
- **Client secret:** keep it out of version control.

Your provider's documentation describes where to find the issuer URL. It is the
base URL that serves `/.well-known/openid-configuration`, for example
`https://accounts.google.com` or `https://auth.example.com/realms/seder`.

## 2. Set the environment

```sh
OIDC_ISSUER_URL=https://auth.example.com/realms/seder
OIDC_CLIENT_ID=seder
OIDC_CLIENT_SECRET=…
OIDC_REDIRECT_URL=https://cms.example.com/admin/oidc/callback
```

Set all four variables or none of them. A partial configuration stops the server
at startup with an error that names the missing variables. The issuer and redirect URLs must use `https`. Plain `http` is
accepted only for `localhost` and loopback addresses, for development.

When the four variables are valid, the login page shows **Sign in with SSO**
above the password form. Without them, the page is unchanged.

## 3. Decide how accounts are matched

When someone returns from the provider, Seder looks for an account in this order:

1. **Existing link.** A user already linked to this provider and subject (`sub`).
   This is the normal path after the first sign-in.
2. **Verified e-mail.** An account whose e-mail matches the verified `email`
   claim, compared case-insensitively. The claim must be present and marked
   `email_verified: true`. Seder links the identity to that account on the first
   match.
3. **Auto-provisioning**, only when `OIDC_AUTO_PROVISION=true`. Seder creates an
   account named after the e-mail address, with an unusable password, and the role
   from `OIDC_DEFAULT_ROLE`.
4. Otherwise the sign-in is refused.

The `sub` claim alone never decides a match. Two providers can issue the same
subject, so each link is keyed on the pair of issuer and subject.

Some rules are deliberate:

- **Auto-provisioning is off by default.** Turn it on only when every account at
  your provider should have access to Seder.
- **The role cannot be `admin`.** Seder refuses to start with
  `OIDC_DEFAULT_ROLE=admin`. An administrator is never granted by a claim from the
  provider. Promote people by hand under **Settings → Users & access**.
- **Inactive accounts stay inactive.** A deactivated user cannot sign in through
  SSO either.

For step 2 to work, the e-mail address must be stored on the account. Open
**Settings → Users & access**, then **Manage** on the user, and enter the address
in the **Email** field.

## 4. Test it safely

1. Sign in with your local administrator account and keep that session open.
2. Open a private browser window and use **Sign in with SSO**.
3. Check the outcome under **Settings → Audit log**. Successful sign-ins are recorded
   as `oidc_login`. Refusals are recorded as `oidc_login_failed` with the reason.

## How it protects you

- **Replay and forgery:** each attempt has its own `state` and `nonce`. A callback
  with an unknown or reused `state` is refused.
- **Expiry:** an attempt that is not completed within 10 minutes is discarded.
  Seder keeps at most 1000 pending attempts.
- **Token checks:** the ID token must be signed by the provider's published keys,
  carry the expected issuer, audience and nonce, and not be expired.
- **Rate limiting:** failed SSO attempts share the login rate limiter with local
  passwords, by IP address and by user.
- **Audit:** every outcome is recorded, including the refusal reason.

## Operating notes

- **Pending attempts are held in memory.** A callback must reach the same process
  that started the sign-in. Behind a load balancer, enable sticky sessions or run a
  single instance.
- **Discovery and keys are fetched on each sign-in** from the provider. Key
  rotation is therefore picked up without a restart, and a provider outage stops
  SSO but not local sign-in.
- **Break-glass access.** Keep at least one local administrator with a strong
  password. If SSO is misconfigured and you have no other access, run
  `RECOVERY_PASSWORD=… seder reset-admin <username>` on the server. See
  [Deployment](@/developer-guide/deployment.md#emergency-admin-recovery).
- **Rotating the client secret.** Change `OIDC_CLIENT_SECRET` and restart. Existing
  sessions remain valid until they expire.

For the design decisions and their reasoning, read
[ADR 0084](https://github.com/guttenbergovitz/seder/blob/main/documentation/adr/0084-oidc-single-sign-on.md).
