// Optional workerd integration test. Run from services/oauth (see README).
const { Miniflare, convertV4MiniflareOptions } = require("miniflare");
const { randomBytes, createHash } = require("node:crypto");
const assert = require("node:assert/strict");
const test = require("node:test");
const config = JSON.parse(require("node:fs").readFileSync("wrangler.jsonc", "utf8"));

test("workerd runs both providers with local rate limiting and simulated upstreams", async t => {
  const calls = [];
  const [{ name, namespace_id, simple }] = config.ratelimits;
  const instance = new Miniflare(convertV4MiniflareOptions({
    modules: true, scriptPath: config.main, compatibilityDate: config.compatibility_date,
    bindings: {
      GITHUB_CLIENT_ID: "gh", GITHUB_CLIENT_SECRET: "test-gh",
      BITBUCKET_CLIENT_ID: "bb", BITBUCKET_CLIENT_SECRET: "test-bb",
      OAUTH_SESSION_KEY: randomBytes(32).toString("base64"),
    },
    ratelimits: { [name]: { namespace_id, simple } },
    outboundService: async req => {
      assert.match(req.headers.get("content-type"), /^application\/x-www-form-urlencoded/);
      calls.push(new URLSearchParams(await req.text()).get("grant_type"));
      return Response.json({ access_token: "access", refresh_token: "refresh", expires_in: 3600 });
    },
  }));
  t.after(() => instance.dispose());
  for (const provider of ["bitbucket", "github"]) {
    const base = "https://" + config.routes[0].pattern + "/auth/" + provider;
    const request = (path, headers = {}, body) => instance.dispatchFetch(base + path, {
      method: body ? "POST" : "GET", redirect: "manual",
      headers: { "CF-Connecting-IP": "192.0.2.1", ...headers }, body,
    });
    const verifier = randomBytes(32).toString("base64url");
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    const start = await request("?port=45111&challenge=" + challenge);
    assert.equal(start.status, 303);
    const state = new URL(start.headers.get("location")).searchParams.get("state");
    const callback = await request("/callback?code=demo&state=" + state, {
      Cookie: start.headers.get("set-cookie").split(";")[0],
    });
    assert.equal(callback.status, 303);
    const ticket = new URL(callback.headers.get("location")).searchParams.get("ticket");
    for (const [path, data] of [["/exchange", { ticket, verifier }], ["/refresh", { refresh_token: "refresh" }]]) {
      const result = await request(path, { "Content-Type": "application/json" }, JSON.stringify(data));
      assert.equal(result.status, 200);
      assert.equal((await result.json()).access_token, "access");
    }
  }
  assert.deepEqual(calls, ["authorization_code", "refresh_token", "authorization_code", "refresh_token"]);
});
