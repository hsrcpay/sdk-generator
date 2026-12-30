// End-to-end test of the generated TypeScript SDK: a real HTTP server, the real fetch, every runtime feature.
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { createHmac } from "node:crypto";
import { createServer } from "node:net";
import {
  AcmeApiError,
  AcmeClient,
  AcmeConnectionError,
  AcmeInternalServerError,
  AcmeNotFoundError,
  AcmeOutcomeUnknownError,
  AcmeRateLimitError,
  AcmeTimeoutError,
  AcmeValidationError,
  API_VERSION,
  ErrorCode,
  ErrorKind,
  WebhookSignatureError,
  classifyError,
  constructWebhookEvent,
  verifyWebhookSignature,
} from "./out/src/index";

type Seen = { method: string; path: string; search: URLSearchParams; headers: Headers; body: unknown };
type Reply = { status?: number; body?: unknown; headers?: Record<string, string>; delayMs?: number };

let seen: Seen[] = [];
let replies: Reply[] = [];
let server: ReturnType<typeof Bun.serve>;

const charge = (id: string) => ({ id, amount: 100, currency: "USD", status: "succeeded", created_at: "2026-12-19T00:00:00Z" });
const keyInUse: Reply = { status: 409, body: { error: { type: "conflict", code: "idempotency_key_in_use", message: "still running" } } };
const ok = (data: unknown, status = 200): Reply => ({ status, body: { data } });

beforeAll(() => {
  server = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url);
      const text = await request.text();
      seen.push({ method: request.method, path: url.pathname, search: url.searchParams, headers: request.headers, body: text ? JSON.parse(text) : undefined });
      const reply = replies.shift() ?? { status: 500, body: { error: "no reply queued" } };
      if (reply.delayMs) await Bun.sleep(reply.delayMs);
      return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), {
        status: reply.status ?? 200,
        headers: { "content-type": "application/json", "x-request-id": `req_${seen.length}`, ...reply.headers },
      });
    },
  });
});
afterAll(() => server.stop(true));
beforeEach(() => {
  seen = [];
  replies = [];
});

const client = () => new AcmeClient({ apiKey: "sk_test_123", baseUrl: server.url.origin, retryDelayMs: 1 });

describe("client", () => {
  test("reads the key from the environment when none is given", () => {
    const saved = process.env.ACME_API_KEY;
    delete process.env.ACME_API_KEY;
    expect(() => new AcmeClient()).toThrow("ACME_API_KEY");
    process.env.ACME_API_KEY = "sk_test_env";
    expect(() => new AcmeClient()).not.toThrow();
    if (saved === undefined) delete process.env.ACME_API_KEY;
    else process.env.ACME_API_KEY = saved;
  });
});

describe("requests", () => {
  test("sends auth, version and user agent headers and encodes path params", async () => {
    replies.push(ok(charge("ch 1")));
    const result = await client().charges.retrieve("ch 1");
    expect(result.id).toBe("ch 1");
    expect(seen[0]!.path).toBe("/v1/charges/ch%201");
    expect(seen[0]!.headers.get("authorization")).toBe("Bearer sk_test_123");
    expect(seen[0]!.headers.get("acme-version")).toBe(API_VERSION);
    expect(seen[0]!.headers.get("user-agent")).toStartWith("acme-node/");
  });

  test("splits query and body fields, sends arrays and false flags", async () => {
    replies.push(ok(charge("ch_1"), 201), { body: { data: [], total: 0, page: 1, limit: 10, pages: 0 } });
    await client().charges.create({ account_id: "acc_1", amount: 100, currency: "USD", description: null });
    expect(seen[0]!.search.get("account_id")).toBe("acc_1");
    expect(seen[0]!.body).toEqual({ amount: 100, currency: "USD", description: null });

    await client().charges.list({ status: ["pending", "failed"], include_deleted: false, guest: "false" });
    expect(seen[1]!.search.getAll("status")).toEqual(["pending", "failed"]);
    expect(seen[1]!.search.getAll("include_deleted")).toEqual(["false"]);
    expect(seen[1]!.search.getAll("guest")).toEqual(["false"]);
    expect(seen[1]!.search.has("limit")).toBe(false);
  });

  test("refuses text that breaks a pattern, without showing it", async () => {
    const card = "4242424242424242";
    const calls: [string, () => unknown][] = [
      ["bin", () => client().cardLookups.create({ bin: card })],
      ["bin", () => client().cardLookups.create({ bin: "123456\n" })],
      ["expiry.month", () => client().cardLookups.create({ bin: "424242", expiry: { month: card } })],
      ["number", () => client().paymentMethods.create({ type: "card", number: `${card} x` })],
    ];
    for (const [field, call] of calls) {
      const error = await Promise.resolve().then(call).then(() => undefined, (e: unknown) => e);
      expect(error).toBeInstanceOf(AcmeValidationError);
      expect(String(error)).toContain(field);
      expect(Bun.inspect(error)).not.toContain(card);
    }
    expect(seen).toHaveLength(0);

    replies.push(ok({ brand: "visa" }));
    await client().cardLookups.create({ bin: "42424242", expiry: { month: "12" } });
    expect(seen[0]!.body).toEqual({ bin: "42424242", expiry: { month: "12" } });
  });

  test("validates params before sending", async () => {
    // @ts-expect-error amount is required
    expect(() => client().charges.create({ currency: "USD" })).toThrow(AcmeValidationError);
    expect(() => client().charges.create({ amount: 0, currency: "USD" })).toThrow(/amount/);
    expect(seen).toHaveLength(0);
  });

  test("sends a union body as is", async () => {
    replies.push(ok({ id: "pm_1", type: "card" }));
    const method = await client().paymentMethods.create({ type: "card", number: "4242" });
    expect(method.id).toBe("pm_1");
    expect(seen[0]!.body).toEqual({ type: "card", number: "4242" });
  });

  test("refuses the wrong kind of key", () => {
    expect(() => new AcmeClient({ apiKey: "pk_test_1" })).toThrow(/secret/);
    expect(() => new AcmeClient({ apiKey: " " })).toThrow(/apiKey/);
  });
});

describe("retries and idempotency", () => {
  test("a POST gets one generated idempotency key, reused on every retry", async () => {
    replies.push({ status: 503 }, { status: 502 }, ok(charge("ch_1"), 201));
    await client().charges.create({ amount: 100, currency: "USD" });
    expect(seen).toHaveLength(3);
    const keys = seen.map((s) => s.headers.get("idempotency-key"));
    expect(keys[0]).toStartWith("acme_");
    expect(new Set(keys).size).toBe(1);
  });

  test("a caller key wins", async () => {
    replies.push(ok(charge("ch_1"), 201));
    await client().charges.create({ amount: 100, currency: "USD" }, { idempotencyKey: "order-42" });
    expect(seen[0]!.headers.get("idempotency-key")).toBe("order-42");
  });

  test("a key that is still in use is retried with the same key", async () => {
    replies.push(keyInUse, ok(charge("ch_1"), 201));
    expect((await client().charges.create({ amount: 100, currency: "USD" })).id).toBe("ch_1");
    expect(seen).toHaveLength(2);
    expect(seen[1]!.headers.get("idempotency-key")).toBe(seen[0]!.headers.get("idempotency-key"));
  });

  test("a key that stays in use is an unknown outcome, not a conflict", async () => {
    replies.push(keyInUse, keyInUse, keyInUse);
    const error = await client().charges.create({ amount: 100, currency: "USD" }).catch((e) => e);
    expect(error).toBeInstanceOf(AcmeOutcomeUnknownError);
    expect(error).not.toBeInstanceOf(AcmeApiError);
    expect(error.idempotencyKey).toBe(seen[0]!.headers.get("idempotency-key"));
    expect(error.cause.status).toBe(409);
    expect(classifyError(error)).toEqual({ kind: ErrorKind.OUTCOME_UNKNOWN, retryable: false });
    expect(seen).toHaveLength(3);
  });

  test("an endpoint has its own timeout, and a client timeout wins", async () => {
    replies.push({ ...ok(charge("ch_1")), delayMs: 1500 }, { ...ok(charge("ch_1")), delayMs: 1500 });
    const error = await client().charges.capture("ch_1").catch((e) => e);
    expect(error).toBeInstanceOf(AcmeTimeoutError);
    expect(error.idempotencyKey).toBe(seen[0]!.headers.get("idempotency-key"));
    const patient = new AcmeClient({ apiKey: "sk_test_123", baseUrl: server.url.origin, timeoutMs: 10_000 });
    expect((await patient.charges.capture("ch_1")).id).toBe("ch_1");
  });

  test("an operation marked x-acme-retry: false is sent once", async () => {
    replies.push({ status: 503, body: { error: { type: "api_error", code: "unavailable", message: "down" } } });
    await expect(client().charges.capture("ch_1")).rejects.toBeInstanceOf(AcmeInternalServerError);
    expect(seen).toHaveLength(1);
  });

  test("honors Retry-After and stops after maxRetries", async () => {
    replies.push({ status: 429, headers: { "retry-after": "0" } }, { status: 429, headers: { "retry-after": "0" } }, { status: 429, headers: { "retry-after": "0" } });
    const error = await client().charges.retrieve("ch_1").catch((e) => e);
    expect(error).toBeInstanceOf(AcmeRateLimitError);
    expect(error.retryAfter).toBe(0);
    expect(seen).toHaveLength(3);
  });

  test("network failures are retried", async () => {
    let calls = 0;
    const flaky = new AcmeClient({
      apiKey: "sk_test_1",
      baseUrl: server.url.origin,
      retryDelayMs: 1,
      fetch: (input, init) => (++calls === 1 ? Promise.reject(new Error("socket hang up")) : fetch(input, init)),
    });
    replies.push(ok(charge("ch_1")));
    expect((await flaky.charges.retrieve("ch_1")).id).toBe("ch_1");
    expect(calls).toBe(2);
  });

  for (const [mode, expected] of [["cut", AcmeConnectionError], ["stall", AcmeTimeoutError]] as const) {
    test(`a body that breaks off (${mode}) is retried, then reported as an SDK error`, async () => {
      const good = JSON.stringify({ data: charge("ch_1") });
      let requests = 0;
      let bad = 1;
      const broken = createServer((socket) => {
        socket.on("error", () => {});
        socket.once("data", () => {
          requests += 1;
          const head = `HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: ${good.length}\r\nconnection: close\r\n\r\n`;
          if (requests > bad) return void socket.end(head + good);
          socket.write(head + good.slice(0, 8), () => {
            if (mode === "cut") setTimeout(() => socket.destroy(), 20);
          });
        });
      });
      await new Promise<void>((resolve) => broken.listen(0, "127.0.0.1", resolve));
      try {
        const { port } = broken.address() as { port: number };
        const acme = new AcmeClient({ apiKey: "sk_test_1", baseUrl: `http://127.0.0.1:${port}`, retryDelayMs: 1, maxRetries: 1, timeoutMs: 200 });
        expect((await acme.charges.retrieve("ch_1")).id).toBe("ch_1");
        expect(requests).toBe(2);
        bad = Infinity;
        const post = await acme.charges.create({ amount: 1, currency: "USD" }, { idempotencyKey: "order-42" }).catch((e) => e);
        expect(post).toBeInstanceOf(expected);
        expect(post.idempotencyKey).toBe("order-42");
        expect(await acme.charges.retrieve("ch_1").catch((e) => e)).toBeInstanceOf(expected);
        expect(requests).toBe(6);
      } finally {
        broken.close();
      }
    });
  }
});

describe("errors", () => {
  test("maps the error envelope to a typed error", async () => {
    replies.push({ status: 404, body: { error: { type: "invalid_request", code: "resource_missing", message: "No such charge", param: "id", request_id: "req_abc" } } });
    const error = await client().charges.retrieve("nope").catch((e) => e);
    expect(error).toBeInstanceOf(AcmeNotFoundError);
    expect(error).toBeInstanceOf(AcmeApiError);
    expect(error.errorCode).toBe(ErrorCode.RESOURCE_MISSING);
    expect(error.type).toBe("invalid_request");
    expect(error.param).toBe("id");
    expect(error.requestId).toBe("req_abc");
    expect(error.message).toBe("No such charge");
  });

  test("reads the older envelope too", async () => {
    replies.push({ status: 409, body: { success: false, message: "Conflict", error: { code: 409, message: "busy", details: { code: "in_use", field: "x" } } } });
    const error = await client().charges.retrieve("ch_1").catch((e) => e);
    expect(error.status).toBe(409);
    expect(error.errorCode).toBe("in_use");
    expect(error.param).toBe("x");
    expect(error.requestId).toBe("req_1");
  });
});

describe("pagination and raw responses", () => {
  test("iterates every page with for await", async () => {
    replies.push(
      { body: { data: [charge("a"), charge("b")], total: 5, page: 1, limit: 2, pages: 3 } },
      { body: { data: [charge("c"), charge("d")], total: 5, page: 2, limit: 2, pages: 3 } },
      { body: { data: [charge("e")], total: 5, page: 3, limit: 2, pages: 3 } },
    );
    const ids: string[] = [];
    for await (const item of client().charges.list({ limit: 2 })) ids.push(item.id);
    expect(ids).toEqual(["a", "b", "c", "d", "e"]);
    expect(seen.map((s) => s.search.get("page"))).toEqual([null, "2", "3"]);
    expect(seen.every((s) => s.search.get("limit") === "2")).toBe(true);
  });

  test("awaiting a list gives one page", async () => {
    replies.push({ body: { data: [charge("a")], total: 1, page: 1, limit: 10, pages: 1 } });
    const page = await client().charges.list();
    expect(page.total).toBe(1);
    expect(page.data[0]!.id).toBe("a");
  });

  test("withResponse exposes the HTTP response", async () => {
    replies.push(ok(charge("ch_1")));
    const { data, response, requestId } = await client().charges.retrieve("ch_1").withResponse();
    expect(data.id).toBe("ch_1");
    expect(response.status).toBe(200);
    expect(requestId).toBe("req_1");
  });

  test("delete resolves to undefined", async () => {
    replies.push({ status: 204 });
    expect(await client().charges.delete("ch_1")).toBeUndefined();
  });
});

describe("webhooks", () => {
  const secret = "whsec_test";
  const body = JSON.stringify({ id: "evt_1", type: "charge.succeeded", data: { id: "ch_1" } });
  const now = 1_766_102_400;
  const sign = (t: number, s = secret) => `t=${t},v1=${createHmac("sha256", s).update(`${t}.${body}`).digest("hex")}`;

  test("accepts a fresh timestamped signature", async () => {
    const event = await constructWebhookEvent<{ id: string }>({ payload: body, signature: sign(now), secret, now });
    expect(event.data.id).toBe("ch_1");
  });

  test("reads the signature from headers and accepts rotated secrets", async () => {
    const headers = new Headers({ "Acme-Signature": sign(now, "whsec_new") });
    await verifyWebhookSignature({ payload: new TextEncoder().encode(body), signature: headers, secret: ["whsec_old", "whsec_new"], now });
  });

  test("rejects old, tampered and unsigned deliveries", async () => {
    await expect(verifyWebhookSignature({ payload: body, signature: sign(now - 301), secret, now })).rejects.toBeInstanceOf(WebhookSignatureError);
    await expect(verifyWebhookSignature({ payload: `${body} `, signature: sign(now), secret, now })).rejects.toThrow(/does not match/);
    await expect(verifyWebhookSignature({ payload: body, signature: undefined, secret })).rejects.toThrow(/Missing/);
  });

  test("accepts the legacy hex signature", async () => {
    const legacy = `sha256=${createHmac("sha256", secret).update(body).digest("hex")}`;
    await verifyWebhookSignature({ payload: body, signature: legacy, secret });
  });
});
