# Two-step sign-in

Besides the password, sign-in can ask for a code from an app on the user's phone
(Google Authenticator, Microsoft Authenticator, 1Password or any other TOTP app).
A stolen or guessed password alone then opens nothing. It works without internet:
the phone and the server only need roughly the same time.

## Turn it on

Click your initials at the top right, **Two-step sign-in**, type your password,
scan the QR code and type the code the app shows. Then save the eight recovery
codes somewhere other than the phone: each lets you in once without it, and they
are shown only then. Your other sessions end; this one stays.

Each person turns it on for their own account. API keys and shared demo accounts
cannot have it. Accounts that sign in through SSO (SAML, OIDC, LDAP) use the
second step of that service.

## Sign in

After the password, type the 6-digit code or a recovery code. A code works once,
and up to 30 seconds early or late. After five wrong codes within 15 minutes no
code is taken for that account for 15 minutes; the security log shows each one, as
it means someone knows the password.

`POST /api/v1/auth/login` takes the code as `code`. Without one it answers `401`
with `"two_step_required": true`. The `voltrus` command line and the
native console ask for it.

## The phone is gone

- **With a recovery code:** sign in with it, turn two-step sign-in off with your
  password and another recovery code, then on again with the new phone.
- **Without one:** an admin turns it off under **Data Manager › Users**. The user
  is signed out everywhere and signs in with the password alone. The audit log
  records it (`two_step_reset`).
- **The only admin:** `voltrus --reset-admin-password` on the server sets a new
  password and turns two-step sign-in off for `admin`.

## The server's secret

The authenticator secrets are encrypted with `auth_secret`. Without one in
`config.yaml` the server makes it once and keeps it in `auth-secret` beside the
database (older versions made a new one at every start, which signed everyone out). **Back it up with the database.** Without it codes stop working and only
recovery codes and the ways above let people in. The two servers of a hot-standby
pair need the same `auth_secret` in both configs.

## Not covered

- It cannot be required for everyone or for a role yet; the user list shows who
  has it on.
- Studio's **Deploy to a server** has no field for the code: deploy with an
  account that does not have two-step sign-in on.
- The station account of a local station signs in by itself, without a code.
- Electronic signatures ask for the password, not for a code.
- The phone apps are paired with a QR code of their own and do not ask for one.
