{{ header }}
import { {{ prefix }}Error } from "./errors";

/** Headers that carry the signature of a delivery, in the order they are read. */
export const WEBHOOK_SIGNATURE_HEADERS = [{% for h in webhooks.headers %}{{ h | tojson }}{% if not loop.last %}, {% endif %}{% endfor %}] as const;
/** Largest accepted age of a timestamped signature, in seconds. */
export const DEFAULT_WEBHOOK_TOLERANCE_SECONDS = {{ webhooks.tolerance_seconds }};

/** The signature is missing, malformed, too old or does not match the payload and secret. */
export class WebhookSignatureError extends {{ prefix }}Error {}

/** A webhook delivery. `data` is the event payload; read its fields as the event type documents them. */
export type WebhookEvent<T = unknown> = {
  id: string;
  [key: string]: unknown;
  data: T;
};

export type WebhookPayload = string | Uint8Array | ArrayBuffer;

export type VerifyWebhookParams = {
  /** The raw request body, exactly as received. A re-serialized object does not verify. */
  payload: WebhookPayload;
  /** The signature header value (`{{ webhooks.headers[0] }}`), or the request headers. */
  signature: string | null | undefined | Headers | Record<string, string | string[] | undefined>;
  /** The endpoint's signing secret. Several secrets are accepted while you rotate it. */
  secret: string | string[];
  /** Largest accepted age of a timestamped signature, in seconds. */
  toleranceSeconds?: number;
  /** Current time in seconds, for tests. */
  now?: number;
};

const encoder = new TextEncoder();

const bytes = (payload: WebhookPayload): Uint8Array =>
  typeof payload === "string" ? encoder.encode(payload) : payload instanceof Uint8Array ? payload : new Uint8Array(payload);

async function hmacHex(secret: string, data: Uint8Array): Promise<string> {
  const key = await crypto.subtle.importKey("raw", encoder.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const view = new Uint8Array(data.byteLength);
  view.set(data);
  const signature = new Uint8Array(await crypto.subtle.sign("HMAC", key, view));
  return Array.from(signature, (b) => b.toString(16).padStart(2, "0")).join("");
}

function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

function headerValue(signature: VerifyWebhookParams["signature"]): string | undefined {
  if (signature === null || signature === undefined) return undefined;
  if (typeof signature === "string") return signature;
  for (const name of WEBHOOK_SIGNATURE_HEADERS) {
    const value = signature instanceof Headers ? signature.get(name) : (signature[name] ?? signature[name.toLowerCase()]);
    const first = Array.isArray(value) ? value[0] : value;
    if (typeof first === "string" && first !== "") return first;
  }
  return undefined;
}

/**
 * Checks the signature of a delivery. Accepted formats, in order:{% for s in webhooks.schemes %}
{% if s == "timestamped" %}
 * - `t=<unix seconds>,v1=<hex>`: HMAC-SHA256 of `<t>.<body>`, at most `toleranceSeconds` old; several `v1=` are allowed.
{% elif s == "hex" %}
 * - `sha256=<hex>`: HMAC-SHA256 of the body.
{% endif %}{% endfor %}
 *
 * Throws `WebhookSignatureError` when it does not verify.
 */
export async function verifyWebhookSignature(params: VerifyWebhookParams): Promise<void> {
  const header = headerValue(params.signature);
  if (!header) throw new WebhookSignatureError("Missing webhook signature header");
  const secrets = Array.isArray(params.secret) ? params.secret : [params.secret];
  if (secrets.length === 0 || secrets.some((s) => typeof s !== "string" || s === "")) {
    throw new WebhookSignatureError("A webhook signing secret is required");
  }
  const body = bytes(params.payload);
{% if "timestamped" in webhooks.schemes %}
  const parts = header.split(",").map((part) => part.trim().split("=", 2) as [string, string | undefined]);
  const timestamp = parts.find(([k]) => k === "t")?.[1];
  const signatures = parts.filter(([k]) => k === "v1").map(([, v]) => v ?? "");
  if (timestamp !== undefined && signatures.length > 0) {
    const t = Number(timestamp);
    if (!Number.isInteger(t)) throw new WebhookSignatureError("Malformed webhook signature timestamp");
    const now = params.now ?? Math.floor(Date.now() / 1000);
    const tolerance = params.toleranceSeconds ?? DEFAULT_WEBHOOK_TOLERANCE_SECONDS;
    if (Math.abs(now - t) > tolerance) throw new WebhookSignatureError("Webhook signature timestamp is outside the tolerance");
    const signed = new Uint8Array([...encoder.encode(`${timestamp}.`), ...body]);
    for (const secret of secrets) {
      const expected = await hmacHex(secret, signed);
      if (signatures.some((s) => constantTimeEqual(expected, s))) return;
    }
    throw new WebhookSignatureError("Webhook signature does not match the payload");
  }
{% endif %}
{% if "hex" in webhooks.schemes %}
  if (header.startsWith("sha256=")) {
    for (const secret of secrets) {
      if (constantTimeEqual(`sha256=${await hmacHex(secret, body)}`, header)) return;
    }
    throw new WebhookSignatureError("Webhook signature does not match the payload");
  }
{% endif %}
  throw new WebhookSignatureError("Unrecognized webhook signature format");
}

/** Verifies the signature, then parses the body. Throws `WebhookSignatureError` or `{{ prefix }}Error` (not JSON). */
export async function constructWebhookEvent<T = unknown>(params: VerifyWebhookParams): Promise<WebhookEvent<T>> {
  await verifyWebhookSignature(params);
  const text = typeof params.payload === "string" ? params.payload : new TextDecoder().decode(bytes(params.payload));
  try {
    return JSON.parse(text) as WebhookEvent<T>;
  } catch (error) {
    throw new {{ prefix }}Error("Webhook body is not valid JSON", { cause: error });
  }
}
