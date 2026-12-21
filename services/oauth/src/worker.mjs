const origin = "https://gitcachalot.emrekesler.com.tr";
const providers = {
  github: {
    authorize: "https://github.com/login/oauth/authorize",
    token: "https://github.com/login/oauth/access_token",
  },
  bitbucket: {
    authorize: "https://bitbucket.org/site/oauth2/authorize",
    token: "https://bitbucket.org/site/oauth2/access_token",
  },
};
const encoder = new TextEncoder();
const random = size => crypto.getRandomValues(new Uint8Array(size));
const encode = bytes => btoa(String.fromCharCode(...bytes))
  .replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
const decode = text => Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), c => c.charCodeAt(0));
const proof = /^[A-Za-z0-9_-]{43}$/;
const validString = value => typeof value === "string" && value.length > 0 && value.length <= 8192;

function response(status, body, headers = {}) {
  return new Response(body, { status, headers: {
    "Cache-Control": "no-store",
    "Referrer-Policy": "no-referrer",
    "Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'; base-uri 'none'",
    "X-Content-Type-Options": "nosniff",
    ...headers,
  } });
}

const invalid = () => response(400, "Invalid or expired request. Start again in GitCachalot.");
const unavailable = () => response(503, "Sign-in unavailable. Try again later.");
function redirect(location, cookie) {
  return response(303, null, { Location: location, "Set-Cookie": cookie });
}

// A sealed browser session and a desktop ticket have different purposes and lifetimes.
async function seal(key, purpose, data, seconds) {
  const iv = random(12);
  const plain = JSON.stringify({ ...data, until: Date.now() + seconds * 1000 });
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: encoder.encode(purpose) }, key, encoder.encode(plain),
  );
  return encode([...iv, ...new Uint8Array(ciphertext)]);
}

async function unseal(key, purpose, value) {
  if (!validString(value) || !/^[A-Za-z0-9_-]+$/.test(value)) return null;
  try {
    const bytes = decode(value);
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: bytes.slice(0, 12), additionalData: encoder.encode(purpose) },
      key, bytes.slice(12),
    );
    const data = JSON.parse(new TextDecoder().decode(plain));
    return data.until > Date.now() ? data : null;
  } catch {
    return null;
  }
}

async function start(params, provider, client, key, cookie) {
  const port = params.get("port");
  const challenge = params.get("challenge");
  if (!/^\d{4,5}$/.test(port) || +port < 1024 || +port > 65535 ||
      !proof.test(challenge) || params.size !== 2) return invalid();

  const state = encode(random(32));
  const session = await seal(key, provider + ":session", { state, port: +port, challenge }, 600);
  const url = new URL(providers[provider].authorize);
  url.searchParams.set("client_id", client);
  url.searchParams.set("response_type", "code");
  url.searchParams.set("state", state);
  if (provider === "github") {
    url.searchParams.set("redirect_uri", origin + "/auth/github/callback");
    url.searchParams.set("scope", "repo user:email");
    url.searchParams.set("code_challenge", challenge);
    url.searchParams.set("code_challenge_method", "S256");
  }
  // Bitbucket uses its registered callback and consumer permissions.
  return redirect(url.href, cookie(session, 600));
}

async function callback(request, params, provider, key, name, cookie) {
  const value = (request.headers.get("Cookie") || "").split(";").map(s => s.trim())
    .find(s => s.startsWith(name + "="))?.slice(name.length + 1);
  const session = await unseal(key, provider + ":session", value);
  if (!session || params.getAll("state").length !== 1 || params.get("state") !== session.state) {
    return invalid();
  }
  const dest = new URL("http://127.0.0.1:" + session.port + "/oauth/" + provider);
  if (params.has("error")) {
    dest.searchParams.set("error", "access_denied");
  } else {
    const code = params.get("code");
    if (!validString(code) || code.length > 2048 || params.getAll("code").length !== 1) return invalid();
    const ticket = await seal(key, provider + ":ticket", { code, challenge: session.challenge }, 60);
    dest.searchParams.set("ticket", ticket);
  }
  return redirect(dest.href, cookie("", 0));
}

async function readBody(request) {
  if (request.headers.get("Content-Type")?.split(";")[0].trim() !== "application/json" ||
      request.headers.has("Origin") || request.headers.has("Sec-Fetch-Site") ||
      !request.body || Number(request.headers.get("Content-Length")) > 16384) return null;
  const reader = request.body.getReader();
  const decoder = new TextDecoder();
  let text = "", size = 0;
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > 16384) {
      await reader.cancel();
      return null;
    }
    text += decoder.decode(value, { stream: true });
  }
  try { return JSON.parse(text + decoder.decode()); } catch { return null; }
}

async function tokens(request, provider, action, client, secret, key) {
  const data = await readBody(request);
  if (!data) return invalid();
  const form = new URLSearchParams();
  if (action === "exchange") {
    if (typeof data.verifier !== "string" || !proof.test(data.verifier)) return invalid();
    const ticket = await unseal(key, provider + ":ticket", data.ticket);
    const hash = await crypto.subtle.digest("SHA-256", encoder.encode(data.verifier));
    if (!ticket || encode(new Uint8Array(hash)) !== ticket.challenge) return invalid();
    form.set("grant_type", "authorization_code");
    form.set("code", ticket.code);
    if (provider === "github") {
      form.set("redirect_uri", origin + "/auth/github/callback");
      form.set("code_verifier", data.verifier);
    }
  } else {
    if (!validString(data.refresh_token)) return invalid();
    form.set("grant_type", "refresh_token");
    form.set("refresh_token", data.refresh_token);
  }

  const headers = { Accept: "application/json", "User-Agent": "GitCachalot" };
  if (provider === "github") {
    form.set("client_id", client);
    form.set("client_secret", secret);
  } else {
    headers.Authorization = "Basic " + btoa(client + ":" + secret);
  }
  const upstream = await fetch(providers[provider].token, {
    method: "POST", redirect: "manual", headers, body: form, signal: AbortSignal.timeout(10000),
  });
  if (upstream.status === 429 || upstream.status >= 500) return unavailable();
  if (!upstream.ok) return invalid();
  const result = await upstream.json();
  if (result.error) return invalid();
  if (!validString(result.access_token) || !validString(result.refresh_token) ||
      !Number.isSafeInteger(result.expires_in) || result.expires_in <= 0) return unavailable();
  const { access_token, refresh_token, expires_in, refresh_token_expires_in } = result;
  const output = { access_token, refresh_token, expires_in };
  if (Number.isSafeInteger(refresh_token_expires_in)) output.refresh_token_expires_in = refresh_token_expires_in;
  return response(200, JSON.stringify(output), { "Content-Type": "application/json" });
}

async function handle(request, env) {
  const url = new URL(request.url);
  if (url.origin !== origin) return response(404, "Not found");
  const match = /^\/auth\/(github|bitbucket)(?:\/(callback|exchange|refresh))?$/.exec(url.pathname);
  if (!match) return response(404, "Not found");
  const [, provider, action = "start"] = match;
  const post = action === "exchange" || action === "refresh";
  const method = post ? "POST" : "GET";
  if (request.method !== method) return response(405, "Method not allowed", { Allow: method });
  if (post && url.search) return invalid();

  const ip = request.headers.get("CF-Connecting-IP");
  if (!ip || !env.AUTH_LIMIT) return unavailable();
  if (!(await env.AUTH_LIMIT.limit({ key: ip })).success) return response(429, "Try again later");
  const client = env[provider.toUpperCase() + "_CLIENT_ID"];
  const secret = env[provider.toUpperCase() + "_CLIENT_SECRET"];
  if (!client || !secret || !env.OAUTH_SESSION_KEY) return unavailable();
  const bytes = decode(env.OAUTH_SESSION_KEY);
  if (bytes.length !== 32) return unavailable();
  const key = await crypto.subtle.importKey("raw", bytes, "AES-GCM", false, ["encrypt", "decrypt"]);
  const name = "__Host-gc-" + provider;
  const cookie = (value, age) => name + "=" + value + "; Max-Age=" + age + "; Path=/; Secure; HttpOnly; SameSite=Lax";
  if (action === "start") return start(url.searchParams, provider, client, key, cookie);
  if (action === "callback") return callback(request, url.searchParams, provider, key, name, cookie);
  return tokens(request, provider, action, client, secret, key);
}

export default {
  async fetch(request, env) {
    try { return await handle(request, env); } catch { return unavailable(); }
  },
};
