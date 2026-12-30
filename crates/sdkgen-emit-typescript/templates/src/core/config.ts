{{ header }}
import { HttpClient, type FetchLike } from "./http";
import { KeyKind, detectKeyKind, isBrowserLike } from "./key";

export const DEFAULT_BASE_URL = {{ project.base_url | tojson }};
export const DEFAULT_MAX_RETRIES = {{ http.max_retries }};
export const DEFAULT_RETRY_DELAY_MS = {{ http.retry_delay_ms }};
{% if api_version.header %}
/** The API version this SDK is built for, sent as `{{ api_version.header }}`. */
export const API_VERSION = {{ api_version.value | tojson }};
{% endif %}

/** Injected by the build from package.json; the fallback covers tests and source runs. */
declare const __SDK_VERSION__: string | undefined;
export const SDK_VERSION = typeof __SDK_VERSION__ === "string" ? __SDK_VERSION__ : "0.0.0-dev";

export type BaseClientOptions = {
  baseUrl?: string;
  /** Timeout of each attempt in milliseconds. Default: {{ http.timeout_ms_ts }}, longer for the calls that need it. */
  timeoutMs?: number;
  maxRetries?: number;
  /** Base delay of the retry backoff in milliseconds. */
  retryDelayMs?: number;
{% if api_version.header %}
  /** API version to request. Defaults to the version this SDK is built for; change it only with matching types. */
  apiVersion?: string;
{% endif %}
  /** Parse every reply with the SDK schemas and throw `{{ prefix }}ResponseError` on a mismatch. Off by default. */
  validateResponses?: boolean;
  /** Headers added to every request. */
  defaultHeaders?: Record<string, string>;
  /** Custom fetch implementation, mainly for tests. Defaults to the global `fetch`. */
  fetch?: FetchLike;
};
{% if keys %}

const KEY_EXAMPLES: Record<KeyKind, string> = {
{% for k in keys %}
  [KeyKind.{{ k.const }}]: {{ k.example | tojson }},
{% endfor %}
};

/** The client to use with each kind of key. */
const CLIENT_FOR_KEY: Partial<Record<KeyKind, string>> = {
{% for k in keys %}{% if k.client %}
  [KeyKind.{{ k.const }}]: {{ k.client | tojson }},
{% endif %}{% endfor %}
};

const BROWSER_SAFE = new Set<KeyKind>([{% for k in keys %}{% if k.browser_safe %}KeyKind.{{ k.const }}{% if not loop.last %}, {% endif %}{% endif %}{% endfor %}]);

function keyMismatch(clientName: string, expected: KeyKind, actual: KeyKind | undefined): string {
  if (actual === undefined) return `${clientName} needs a ${expected} API key (${KEY_EXAMPLES[expected]})`;
  if (BROWSER_SAFE.has(expected) && !BROWSER_SAFE.has(actual)) {
    return `${clientName} needs a ${expected} key (${KEY_EXAMPLES[expected]}). Never use a ${actual} key in client-side code.`;
  }
  const other = CLIENT_FOR_KEY[actual];
  return `${clientName} needs a ${expected} key (${KEY_EXAMPLES[expected]}). This is a ${actual} key${other ? `: use ${other}` : ""}.`;
}
{% endif %}

/** Validates the key kind and the options, then builds the HTTP client. Throws `TypeError` on misuse. */
/** The environment variable the server-side client reads when no key is given. */
export const API_KEY_ENV = {{ project.api_key_env | tojson }};

/** Reads an environment variable where the runtime has one (Node, Bun, Deno); `undefined` in browsers. */
export const readEnv = (name: string): string | undefined => {
  const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;
  return env?.[name]?.trim() || undefined;
};

export function createHttpClient(
  apiKey: string | undefined,
  expected: KeyKind | undefined,
  options: BaseClientOptions,
  clientName: string,
  keyOption = "apiKey",
): HttpClient {
  if (typeof apiKey !== "string" || apiKey.trim() === "") {
    throw new TypeError(`${clientName}: ${keyOption} is required` + (keyOption === "apiKey" ? ` (or set ${API_KEY_ENV})` : ""));
  }
  const key = apiKey.trim();
{% if keys %}
  if (expected !== undefined) {
    const kind = detectKeyKind(key);
    if (kind !== expected) throw new TypeError(keyMismatch(clientName, expected, kind));
  }
{% endif %}

  const { timeoutMs } = options;
  const maxRetries = options.maxRetries ?? DEFAULT_MAX_RETRIES;
  if (timeoutMs !== undefined && (!Number.isInteger(timeoutMs) || timeoutMs <= 0)) throw new TypeError("timeoutMs must be a positive integer");
  if (!Number.isInteger(maxRetries) || maxRetries < 0) throw new TypeError("maxRetries must be a non-negative integer");

  return new HttpClient({
    apiKey: key,
    baseUrl: options.baseUrl ?? DEFAULT_BASE_URL,
    timeoutMs,
    maxRetries,
    retryDelayMs: options.retryDelayMs ?? DEFAULT_RETRY_DELAY_MS,
{% if api_version.header %}
    apiVersion: options.apiVersion ?? API_VERSION,
{% endif %}
    validateResponses: options.validateResponses ?? false,
    defaultHeaders: options.defaultHeaders ?? {},
    fetch: options.fetch ?? ((input, init) => fetch(input, init)),
    userAgent: `{{ user_agent }}/${SDK_VERSION}`,
  });
}

/** Throws when a client that holds a secret key starts in a browser without the opt-in. */
export const assertServerEnvironment = (dangerouslyAllowBrowser: boolean | undefined, clientName: string): void => {
  if (isBrowserLike() && !dangerouslyAllowBrowser) {
    throw new Error(`${clientName} holds a secret key and must not run in a browser. ` + {{ browser_hint | tojson }});
  }
};
