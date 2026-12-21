import test from "node:test";
import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import worker from "../src/worker.mjs";

const origin = "https://gitcachalot.emrekesler.com.tr";
const env = {
  GITHUB_CLIENT_ID: "client-gh", GITHUB_CLIENT_SECRET: "secret-gh",
  BITBUCKET_CLIENT_ID: "client-bb", BITBUCKET_CLIENT_SECRET: "secret-bb",
  OAUTH_SESSION_KEY: randomBytes(32).toString("base64"),
  AUTH_LIMIT: { limit: async () => ({ success: true }) },
};
const verifier = randomBytes(32).toString("base64url");
const challenge = createHash("sha256").update(verifier).digest("base64url");
const grant = { access_token: "access", refresh_token: "rotated", expires_in: 3600 };

function send(path, { headers, ...init } = {}, config = env) {
  return worker.fetch(new Request(new URL(path, origin), {
    ...init, headers: { "CF-Connecting-IP": "192.0.2.1", ...headers },
  }), config);
}
function post(path, data, headers) {
  return send(path, { method: "POST", body: JSON.stringify(data),
    headers: { "Content-Type": "application/json", ...headers } });
}
async function start(provider) {
  const path = "/auth/" + provider;
  const res = await send(path + "?port=49222&challenge=" + challenge);
  assert.equal(res.status, 303);
  const cookie = res.headers.get("set-cookie");
  assert.match(cookie, /^__Host-gc-.*Max-Age=600; Path=\/; Secure; HttpOnly; SameSite=Lax$/);
  const url = new URL(res.headers.get("location"));
  const state = url.searchParams.get("state");
  assert.ok(state);
  const callback = (suffix, saved = cookie.split(";")[0]) =>
    send(path + "/callback?state=" + state + suffix, { headers: { cookie: saved } });
  return { callback, url, path, state };
}

for (const provider of ["github", "bitbucket"]) {
  test(provider + " browser handoff, exchange and rotation", async t => {
    const gh = provider === "github";
    const { callback, url, path } = await start(provider);
    assert.equal(url.href.split("?")[0], gh ? "https://github.com/login/oauth/authorize" :
      "https://bitbucket.org/site/oauth2/authorize");
    assert.equal(url.searchParams.get("client_id"), gh ? "client-gh" : "client-bb");
    assert.equal(url.searchParams.get("code_challenge"), gh ? challenge : null);
    if (gh) {
      assert.equal(url.searchParams.get("redirect_uri"), origin + path + "/callback");
      assert.equal(url.searchParams.get("code_challenge_method"), "S256");
      assert.equal(url.searchParams.get("scope"), "repo user:email");
    }
    const res = await callback("&code=private-code");
    assert.equal(res.status, 303);
    assert.match(res.headers.get("set-cookie"), /Max-Age=0/);
    const local = new URL(res.headers.get("location"));
    assert.equal(local.origin + local.pathname, "http://127.0.0.1:49222/oauth/" + provider);
    assert.ok(!local.href.includes("private-code"));
    const ticket = local.searchParams.get("ticket");
    const requests = [];
    t.mock.method(globalThis, "fetch", async (url, init) => {
      requests.push({ url, ...init });
      return Response.json({ ...grant, unexpected: "private" });
    });
    const result = await post(path + "/exchange", { ticket, verifier });
    assert.equal(result.status, 200);
    assert.equal(result.headers.get("cache-control"), "no-store");
    assert.deepEqual(await result.json(), grant);
    const refresh = await post(path + "/refresh", { refresh_token: "previous" });
    assert.deepEqual(await refresh.json(), grant);
    assert.equal(requests.length, 2);
    for (const { url, body, headers, redirect } of requests) {
      assert.equal(redirect, "manual");
      assert.equal(url, gh ? "https://github.com/login/oauth/access_token" :
        "https://bitbucket.org/site/oauth2/access_token");
      if (gh) assert.equal(body.get("client_secret"), "secret-gh");
      else assert.equal(headers.Authorization, "Basic " + btoa("client-bb:secret-bb"));
    }
    assert.equal(requests[0].body.get("code"), "private-code");
    assert.equal(requests[0].body.get("code_verifier"), gh ? verifier : null);
    assert.equal(requests[1].body.get("refresh_token"), "previous");
    assert.equal(requests[1].body.get("grant_type"), "refresh_token");
  });
}

test("browser state, cancellation and expiry", async t => {
  const { callback, state } = await start("github");
  assert.notEqual(state, (await start("github")).state);
  assert.equal((await callback("&code=x", "")).status, 400);
  assert.equal((await callback("&state=duplicate&code=x")).status, 400);
  assert.equal((await callback("&error=denied")).headers.get("location"),
    "http://127.0.0.1:49222/oauth/github?error=access_denied");
  const now = Date.now();
  t.mock.method(Date, "now", () => now + 601000);
  assert.equal((await callback("&code=x")).status, 400);
});

test("tickets require the same provider, original verifier and a live session", async t => {
  const { callback } = await start("bitbucket");
  const ticket = new URL((await callback("&code=x")).headers.get("location")).searchParams.get("ticket");
  const upstream = t.mock.method(globalThis, "fetch", () => Response.json(grant));
  const path = "/auth/bitbucket/exchange";
  assert.equal((await post(path, { ticket, verifier: "A".repeat(43) })).status, 400);
  assert.equal((await post(path, { ticket: "bad" + ticket, verifier })).status, 400);
  assert.equal((await post("/auth/github/exchange", { ticket, verifier })).status, 400);
  const now = Date.now();
  t.mock.method(Date, "now", () => now + 61000);
  assert.equal((await post(path, { ticket, verifier })).status, 400);
  assert.equal(upstream.mock.callCount(), 0);
});

test("fixed routes, bounded inputs, no browser token calls and mandatory rate limiting", async () => {
  const path = "/auth/github/refresh";
  assert.equal((await send("https://example.test/")).status, 404);
  assert.equal((await send("/auth/other")).status, 404);
  assert.equal((await send("/auth/github?port=80&challenge=" + challenge)).status, 400);
  assert.equal((await send(path)).status, 405);
  assert.equal((await post(path, {}, { Origin: origin })).status, 400);
  assert.equal((await post(path, { refresh_token: "x".repeat(18000) })).status, 400);
  assert.equal((await send("/auth/github", {}, {})).status, 503);
  assert.equal((await send("/auth/github", {}, {
    ...env, AUTH_LIMIT: { limit: () => ({ success: false }) },
  })).status, 429);
});

test("upstream errors and partial credentials are not returned", async t => {
  const path = "/auth/github/refresh";
  const data = { refresh_token: "old" };
  const mock = t.mock.method(globalThis, "fetch", () => Response.json({ error: "private" }));
  assert.equal((await post(path, data)).status, 400);
  mock.mock.mockImplementation(() => Response.json({ access_token: "partial" }));
  assert.equal((await post(path, data)).status, 503);
  mock.mock.mockImplementation(() => { throw Error("private"); });
  const res = await post(path, data);
  assert.equal(res.status, 503);
  assert.doesNotMatch(await res.text(), /private/);
});
