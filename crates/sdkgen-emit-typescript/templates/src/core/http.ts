{{ header }}
import type { z } from "zod";
import {
  {{ prefix }}AbortError,
  {{ prefix }}ApiError,
  {{ prefix }}ConnectionError,
  {{ prefix }}OutcomeUnknownError,
  {{ prefix }}ResponseError,
  {{ prefix }}TimeoutError,
  makeApiError,
} from "./errors";
import type { MutationOptions, Page } from "./schemas";

export type FetchLike = (input: string, init: RequestInit) => Promise<Response>;

export type HttpClientConfig = {
  apiKey: string;
  baseUrl: string;
  /** Unset: the timeout of the endpoint, or {{ http.timeout_ms_ts }} ms. */
  timeoutMs?: number;
  maxRetries: number;
  /** Base delay of the exponential backoff. */
  retryDelayMs: number;
  fetch: FetchLike;
  userAgent: string;
{% if api_version.header %}
  /** Sent as `{{ api_version.header }}` on every request. */
  apiVersion: string;
{% endif %}
  /** Parse every successful reply with the SDK schema and throw `{{ prefix }}ResponseError` on drift. */
  validateResponses: boolean;
  /** Headers added to every request. */
  defaultHeaders: Record<string, string>;
};

export type QueryValue = string | number | boolean | undefined | null | Array<string | number | boolean>;
export type Query = Record<string, QueryValue>;

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type HttpRequest = {
  method: HttpMethod;
  path: string;
  query?: Query;
  body?: unknown;
  /** The API honors `{{ http.idempotency_header }}` here, so the call is retried with the same key. */
  idempotent?: boolean;
  /** `false` turns retries off for this endpoint. Default: on for safe methods and idempotent calls. */
  retry?: boolean;
  /** Timeout of an endpoint that needs another one than the SDK default. A timeout set by the caller wins. */
  defaultTimeoutMs?: number;
} & MutationOptions;

/** The HTTP exchange behind a result, from `.withResponse()`. */
export type RawResponse = {
  response: Response;
  /** The `{{ http.request_id_header }}` response header. */
  requestId: string | undefined;
  body: unknown;
};

const RETRYABLE_STATUS = new Set([{{ http.retry_statuses | join(", ") }}]);
/** `error.code` of the 409 that says a request with the same idempotency key is still running. */
const KEY_IN_USE: string = {{ idempotency.in_use_code | tojson }};
/** Repeating these never changes the outcome beyond the first success (RFC 9110). */
const SAFE_TO_REPEAT = new Set<HttpMethod>(["GET", "PUT", "DELETE"]);
export const DEFAULT_TIMEOUT_MS = {{ http.timeout_ms_ts }};
const MAX_BACKOFF_MS = {{ http.max_backoff_ms }};
{% if idempotency.auto %}
/** Methods that get an automatic idempotency key. */
const AUTO_IDEMPOTENT = new Set<HttpMethod>([{% for m in idempotency.methods %}"{{ m | upper }}"{% if not loop.last %}, {% endif %}{% endfor %}]);
{% endif %}

/** `Retry-After` in seconds (delta-seconds or HTTP date). */
function retryAfterSeconds(response: Response): number | undefined {
  const raw = response.headers.get("retry-after");
  if (raw === null || raw.trim() === "") return undefined;
  const seconds = Number(raw);
  if (Number.isFinite(seconds) && seconds >= 0) return seconds;
  const date = Date.parse(raw);
  return Number.isNaN(date) ? undefined : Math.max(0, (date - Date.now()) / 1000);
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** A new idempotency key: `{{ idempotency.key_prefix }}` + a random UUID. */
export const newIdempotencyKey = (): string => `{{ idempotency.key_prefix }}${crypto.randomUUID()}`;

/**
 * The result of an API call. Await it for the parsed data, or call `.withResponse()` for the data together with the
 * HTTP response (status, headers, request id).
 */
export class APIPromise<T> extends Promise<T> {
  readonly #raw: Promise<RawResponse>;
  readonly #parsed: Promise<T>;

  constructor(raw: Promise<RawResponse>, parse: (raw: RawResponse) => T) {
    const parsed = raw.then(parse);
    super((resolve, reject) => {
      parsed.then(resolve, reject);
    });
    this.#raw = raw;
    this.#parsed = parsed;
    // Failures reach whoever awaits the call; an unawaited call does not crash the process.
    raw.catch(() => {});
    parsed.catch(() => {});
  }

  /** `.then()` and friends return plain promises. */
  static override get [Symbol.species]() {
    return Promise;
  }

  /** The data and the raw HTTP exchange. */
  async withResponse(): Promise<{ data: T; response: Response; requestId: string | undefined }> {
    const raw = await this.#raw;
    return { data: await this.#parsed, response: raw.response, requestId: raw.requestId };
  }

  /** The raw `Response`; its body is already read. */
  async asResponse(): Promise<Response> {
    return (await this.#raw).response;
  }
}

/**
 * A page of a list. Await it for one page, or iterate it with `for await` to walk every item of every page:
 *
 * ```ts
 * for await (const item of client.things.list({ limit: 100 })) { ... }
 * ```
 */
export class PagePromise<T> extends APIPromise<Page<T>> implements AsyncIterable<T> {
  constructor(
    raw: Promise<RawResponse>,
    parse: (raw: RawResponse) => Page<T>,
    private readonly fetchPage: (page: number) => PagePromise<T>,
  ) {
    super(raw, parse);
  }

  async *[Symbol.asyncIterator](): AsyncIterator<T> {
    let current: Page<T> = await this;
    for (;;) {
      for (const item of current.data) yield item;
      if (current.data.length === 0 || current.page >= current.pages) return;
      current = await this.fetchPage(current.page + 1);
    }
  }

  /** Every item of every page, in one array. Prefer `for await` for large lists. */
  async all(): Promise<T[]> {
    const items: T[] = [];
    for await (const item of this) items.push(item);
    return items;
  }
}

export class HttpClient {
  constructor(private readonly config: HttpClientConfig) {}

  /** Returns the envelope `{{ data_field }}` payload; `undefined` for void responses. */
  data<S extends z.ZodType>(req: HttpRequest, schema: S): APIPromise<z.output<S>>;
  data(req: HttpRequest): APIPromise<void>;
  data(req: HttpRequest, schema?: z.ZodType): APIPromise<unknown> {
    return new APIPromise(this.send(req), (raw) => {
      const body = raw.body as Record<string, unknown> | undefined;
{% if data_field %}
      const data = body?.[{{ data_field | tojson }}];
{% else %}
      const data = body;
{% endif %}
      return schema ? this.check(schema, data, `${req.method} ${req.path} response`) : undefined;
    });
  }

  page<S extends z.ZodType>(req: HttpRequest, item: S): PagePromise<z.output<S>> {
    return new PagePromise(
      this.send(req),
      (raw) => {
        const body = (raw.body ?? {}) as Record<string, unknown>;
        const items = (body[{{ page_items | tojson }}] ?? []) as unknown[];
        if (this.config.validateResponses) {
          for (const entry of items) this.check(item, entry, `${req.method} ${req.path} item`);
        }
        return {
          data: items as z.output<S>[],
{% for f in page_fields %}
          {{ f }}: body.{{ f }} as number,
{% endfor %}
        };
      },
      (page) => this.page({ ...req, query: { ...req.query, page } }, item),
    );
  }

  private check<S extends z.ZodType>(schema: S, value: unknown, label: string): z.output<S> {
    if (!this.config.validateResponses) return value as z.output<S>;
    const result = schema.safeParse(value);
    if (!result.success) throw new {{ prefix }}ResponseError(label, result.error.issues);
    return result.data;
  }

  private buildUrl(path: string, query?: Query): string {
    const url = new URL(path, this.config.baseUrl);
    for (const [key, value] of Object.entries(query ?? {})) {
      // Only absent values are left out: `false` is a filter of its own.
      if (value === undefined || value === null) continue;
      if (Array.isArray(value)) {
        for (const entry of value) url.searchParams.append(key, String(entry));
      } else {
        url.searchParams.set(key, String(value));
      }
    }
    return url.toString();
  }

  private buildInit(req: HttpRequest, idempotencyKey: string | undefined, signal: AbortSignal): RequestInit {
    const headers: Record<string, string> = {
      ...this.config.defaultHeaders,
      {{ auth_header_ts }}: `{{ auth_prefix }}${this.config.apiKey}`,
      Accept: "application/json",
      "User-Agent": this.config.userAgent,
{% if api_version.header %}
      {{ api_version.header | tojson }}: this.config.apiVersion,
{% endif %}
      ...req.headers,
    };
    if (req.body !== undefined) headers["Content-Type"] = "application/json";
    if (idempotencyKey) headers[{{ http.idempotency_header | tojson }}] = idempotencyKey;
    return { method: req.method, headers, body: req.body === undefined ? undefined : JSON.stringify(req.body), signal };
  }

  private idempotencyKey(req: HttpRequest): string | undefined {
    if (req.idempotencyKey) return req.idempotencyKey;
{% if idempotency.auto %}
    if (req.idempotent && AUTO_IDEMPOTENT.has(req.method)) return newIdempotencyKey();
{% endif %}
    return undefined;
  }

  private canRetry(req: HttpRequest, idempotencyKey: string | undefined): boolean {
    if (req.retry === false) return false;
    return SAFE_TO_REPEAT.has(req.method) || (req.idempotent === true && Boolean(idempotencyKey));
  }

  private backoffMs(attempt: number, retryAfter: number | undefined): number {
    if (retryAfter !== undefined) return retryAfter * 1000;
    const exp = this.config.retryDelayMs * 2 ** attempt;
    return Math.min(exp + Math.random() * this.config.retryDelayMs, MAX_BACKOFF_MS);
  }

  private async send(req: HttpRequest): Promise<RawResponse> {
    const url = this.buildUrl(req.path, req.query);
    const timeoutMs = req.timeoutMs ?? this.config.timeoutMs ?? req.defaultTimeoutMs ?? DEFAULT_TIMEOUT_MS;
    // One key for every attempt, so a retried call is applied once.
    const idempotencyKey = this.idempotencyKey(req);
    const maxRetries = this.canRetry(req, idempotencyKey) ? (req.maxRetries ?? this.config.maxRetries) : 0;

    for (let attempt = 0; ; attempt++) {
      const timeoutSignal = AbortSignal.timeout(timeoutMs);
      const signal = req.signal ? AbortSignal.any([req.signal, timeoutSignal]) : timeoutSignal;

      let response: Response;
      let text: string;
      try {
        response = await this.config.fetch(url, this.buildInit(req, idempotencyKey, signal));
        // `fetch` resolves at the headers: the body can still break off or stall, and that is a network failure too.
        text = await response.text();
      } catch (error) {
        if (req.signal?.aborted) throw new {{ prefix }}AbortError();
        const failure = timeoutSignal.aborted
          ? new {{ prefix }}TimeoutError(timeoutMs, idempotencyKey)
          : new {{ prefix }}ConnectionError(error instanceof Error ? error.message : "Network error", { cause: error, idempotencyKey });
        if (attempt >= maxRetries) throw failure;
        await sleep(this.backoffMs(attempt, undefined));
        continue;
      }

      const reply = this.parse(response, text);
      const keyInUse =
        idempotencyKey !== undefined && reply instanceof {{ prefix }}ApiError && reply.status === 409 && reply.errorCode === KEY_IN_USE;
      const retryAfter = retryAfterSeconds(response);
      // A wait longer than the backoff cap (planned maintenance) is reported instead of slept through.
      const waitable = retryAfter === undefined || retryAfter * 1000 <= MAX_BACKOFF_MS;
      if ((RETRYABLE_STATUS.has(response.status) || keyInUse) && attempt < maxRetries && waitable) {
        await sleep(this.backoffMs(attempt, retryAfter));
        continue;
      }
      if (keyInUse) throw new {{ prefix }}OutcomeUnknownError(idempotencyKey, reply);
      if (reply instanceof {{ prefix }}ApiError) throw reply;
      return reply;
    }
  }

  private parse(response: Response, text: string): RawResponse | {{ prefix }}ApiError {
    const requestId = response.headers.get({{ http.request_id_header | tojson }}) ?? undefined;
    let body: unknown;
    try {
      body = text ? JSON.parse(text) : undefined;
    } catch {
      if (!response.ok) {
        return makeApiError({
          status: response.status,
          body: text.slice(0, 200) || response.statusText,
          requestId,
          retryAfter: retryAfterSeconds(response),
          headers: response.headers,
        });
      }
      throw new {{ prefix }}ConnectionError("Response body is not valid JSON");
    }
    if (response.ok) return { response, requestId, body };
    return makeApiError({ status: response.status, body, requestId, retryAfter: retryAfterSeconds(response), headers: response.headers });
  }
}
