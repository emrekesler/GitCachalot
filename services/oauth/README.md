# GitCachalot OAuth service

This Worker handles GitHub and Bitbucket Cloud browser authorization for the [desktop client](../../crates/app/src/oauth.rs). It has no database or runtime dependencies. It sees tokens during exchange and refresh. The Worker code never writes them to storage or logs.

## Local checks

Use Node 22.19 or newer from this directory. The first command requires no packages.

```sh
node --test tests/worker.test.mjs
npm install --no-save --no-package-lock miniflare@5.20261217.0 wrangler@4.176.1
node --test tests/runtime.cjs
npx wrangler deploy --dry-run --outdir dist
```

The runtime test uses workerd with a local rate limiter. Both suites use random session keys and fake providers. No provider credentials or Cloudflare login are required. Keep wrangler.jsonc valid JSON so the runtime test can read the same configuration.

## Desktop protocol

Use the fixed HTTPS origin `https://gitcachalot.emrekesler.com.tr` and replace `{provider}` with `github` or `bitbucket`.

1. Bind an exclusive listener on IPv4 loopback only, using a random OS-assigned port above 1023. Generate a fresh 32-byte random verifier encoded as unpadded base64url. Compute the unpadded base64url SHA-256 digest of the ASCII verifier as the challenge. Keep the verifier in memory.
2. Open `GET /auth/{provider}?port={port}&challenge={challenge}` in the system browser. The Worker starts a ten-minute session using a host-only cookie and random state. Only one session per provider and browser can be active. GitHub also receives the S256 PKCE challenge.
3. Register exactly `https://gitcachalot.emrekesler.com.tr/auth/{provider}/callback` at each provider. The Worker checks the returned state and cookie and redirects to `http://127.0.0.1:{port}/oauth/{provider}?ticket=…` or `?error=access_denied`. Validate the listener Host, path and method. Never log the URL. Return a simple no-store page without external resources. Close the listener on completion, cancellation or timeout.
4. Within 60 seconds, POST JSON `{"ticket":"…","verifier":"…"}` to `/auth/{provider}/exchange` from the native client. The authenticated encrypted ticket holds the authorization code and challenge. Single redemption relies on the provider's one-use authorization code. The Worker has no used-ticket database. Do not retry exchanges automatically.
5. Save the returned access token, refresh token and expiry together in the OS credential store for that profile. Serialize refresh per account. POST JSON `{"refresh_token":"…"}` to `/auth/{provider}/refresh` and replace the previous credentials atomically. Both endpoints return `access_token`, `refresh_token`, `expires_in` (seconds), and optionally `refresh_token_expires_in`. Never follow redirects for these POSTs. Do not send tokens in query strings.

GitHub requires expiring OAuth tokens and asks for `repo user:email`. Bitbucket uses the registered consumer permissions. Review the breadth of private repository access before public rollout. Invalid grants return 400, throttling returns 429, and unavailable service or incomplete upstream results return 503.

## Production controls

- Keep production deployment manual and separate from public PR builds. Anyone able to deploy Worker code can read its runtime secrets and handle user tokens. Restrict deploy rights, require MFA, review changes to source, configuration, tooling and workflows, and deploy only a reviewed commit. Never run an untrusted checkout with production credentials.
- Keep the production Worker disconnected from automatic Git builds. Do not give preview builds production bindings. Disable alternate routes, request logging and live log streaming. Check zone-level logs and forwarding rules separately because callbacks contain codes. The rate limit is per IP and Cloudflare location, not a global quota.
- Set `GITHUB_CLIENT_ID` and `BITBUCKET_CLIENT_ID` as dashboard variables. Use Worker secrets for `GITHUB_CLIENT_SECRET`, `BITBUCKET_CLIENT_SECRET` and `OAUTH_SESSION_KEY` (32 random bytes in standard Base64). Never commit these values. Rotating the session key invalidates pending browser sessions and tickets.
- Verify the Worker name, custom domain, rate-limit namespace and dashboard bindings before deployment. The root path serves the bilingual site built by `site/build.mjs`. Run `node site/preview.mjs` from the repository root to preview it locally. Test both callbacks, denial and refresh with dedicated accounts before distribution.
