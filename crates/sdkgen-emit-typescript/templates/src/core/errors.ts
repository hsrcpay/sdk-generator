{{ header }}
import type { z } from "zod";

export type ValidationIssue = z.core.$ZodIssue;

export class {{ prefix }}Error extends Error {
  constructor(message: string, options?: { cause?: unknown }) {
    super(message, options);
    this.name = new.target.name;
  }
}
{% if error_codes %}

/** Machine-readable error codes the API documents. Other codes can appear; compare with `errorCode`. */
export const ErrorCode = {
{% for c in error_codes %}
  {{ c.const }}: {{ c.value | tojson }},
{% endfor %}
} as const;
export type ErrorCode = (typeof ErrorCode)[keyof typeof ErrorCode];
{% endif %}

export type ApiErrorParams = {
  status: number;
  message: string;
  type?: string;
  errorCode?: string;
  param?: string;
  details?: unknown;
  body?: unknown;
  requestId?: string;
  retryAfter?: number;
  headers?: Headers;
};

/** The API answered with a non-2xx status. Subclasses tell the common statuses apart. */
export class {{ prefix }}ApiError extends {{ prefix }}Error {
  readonly status: number;
  /** Error category from `error.type` (`invalid_request`, `card_error`, ...), when the API sent one. */
  readonly type: string | undefined;
  /** Machine-readable reason from `error.code` (`card_declined`, `idempotency_key_in_use`, ...). */
  readonly errorCode: string | undefined;
  /** Request field the error is about, from `error.param`. */
  readonly param: string | undefined;
  readonly details: unknown;
  readonly body: unknown;
  /** The `{{ http.request_id_header }}` of the request. Include it when you contact support. */
  readonly requestId: string | undefined;
  /** The `Retry-After` response header in seconds. */
  readonly retryAfter: number | undefined;
  readonly headers: Headers | undefined;

  constructor(params: ApiErrorParams) {
    super(params.message);
    this.status = params.status;
    this.type = params.type;
    this.errorCode = params.errorCode;
    this.param = params.param;
    this.details = params.details;
    this.body = params.body;
    this.requestId = params.requestId;
    this.retryAfter = params.retryAfter;
    this.headers = params.headers;
  }
}

{% for e in error_classes %}
/** {{ e.doc }} */
export class {{ prefix }}{{ e.name }} extends {{ prefix }}ApiError {}

{% endfor %}
/** The request never produced a usable HTTP response (DNS, socket, TLS, malformed body). */
export class {{ prefix }}ConnectionError extends {{ prefix }}Error {
  /**
   * The idempotency key the call was sent with, if any. The API may have applied the call: repeat it with
   * `idempotencyKey: error.idempotencyKey`, so it is not applied twice.
   */
  readonly idempotencyKey: string | undefined;

  constructor(message: string, options?: { cause?: unknown; idempotencyKey?: string }) {
    super(message, options);
    this.idempotencyKey = options?.idempotencyKey;
  }
}

export class {{ prefix }}TimeoutError extends {{ prefix }}ConnectionError {
  constructor(timeoutMs: number, idempotencyKey?: string) {
    super(`Request timed out after ${timeoutMs}ms`, { idempotencyKey });
  }
}

/**
 * The API is still working on an earlier request with this idempotency key, so nobody knows yet whether the call went
 * through. It is not a refusal: a new call without the key can apply the change twice. Repeat the call with
 * `idempotencyKey: error.idempotencyKey` to get the outcome.
 */
export class {{ prefix }}OutcomeUnknownError extends {{ prefix }}Error {
  readonly idempotencyKey: string;
  /** The API's last answer. */
  declare readonly cause: {{ prefix }}ApiError;

  constructor(idempotencyKey: string, cause: {{ prefix }}ApiError) {
    super(`The outcome is not known yet: a request with idempotency key ${idempotencyKey} is still running. Repeat the call with the same key.`, { cause });
    this.idempotencyKey = idempotencyKey;
  }
}

export class {{ prefix }}AbortError extends {{ prefix }}Error {
  constructor() {
    super("Request was aborted");
  }
}

/** Thrown before any request is sent when the arguments violate the API contract. */
export class {{ prefix }}ValidationError extends {{ prefix }}Error {
  readonly issues: ValidationIssue[];

  constructor(label: string, issues: ValidationIssue[]) {
    const summary = issues.map((i) => `${i.path.length ? i.path.join(".") : "(root)"}: ${i.message}`).join("; ");
    super(`Invalid ${label}: ${summary}`);
    this.issues = issues;
  }
}

/** Thrown when `validateResponses` is on and the API reply does not match the SDK schema. */
export class {{ prefix }}ResponseError extends {{ prefix }}Error {
  readonly issues: ValidationIssue[];

  constructor(label: string, issues: ValidationIssue[]) {
    const summary = issues.map((i) => `${i.path.length ? i.path.join(".") : "(root)"}: ${i.message}`).join("; ");
    super(`Unexpected ${label} from the API: ${summary}`);
    this.issues = issues;
  }
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown): string | undefined => (typeof value === "string" && value !== "" ? value : undefined);

/**
 * Builds the error for a failed response. Reads `{ error: { type, code, message, param, request_id } }`, and also
 * the older shapes (`error.details.code`, a bare `{ code, field }`, or `error` as a string).
 */
export function makeApiError(params: { status: number; body: unknown; requestId?: string; retryAfter?: number; headers?: Headers }): {{ prefix }}ApiError {
  const { status, body } = params;
  const err = isRecord(body) && isRecord(body.error) ? body.error : undefined;
  const details = err && err.details !== null ? err.details : undefined;
  const errorCode =
    text(err?.code) ?? (isRecord(details) ? text(details.code) : undefined) ?? (isRecord(body) ? text(body.code) : undefined);
  const param = text(err?.param) ?? (isRecord(details) ? text(details.field) : undefined) ?? (isRecord(body) ? text(body.field) : undefined);
  const message =
    text(err?.message) ??
    (isRecord(body) ? (text(body.message) ?? text(body.error)) : text(body)) ??
    errorCode ??
    `Request failed with status ${status}`;
  const init: ApiErrorParams = {
    status,
    message,
    type: text(err?.type),
    errorCode,
    param,
    details,
    body,
    requestId: text(err?.request_id) ?? params.requestId,
    retryAfter: params.retryAfter,
    headers: params.headers,
  };
{% for e in error_classes %}
  if ({{ e.test }}) return new {{ prefix }}{{ e.name }}(init);
{% endfor %}
  return new {{ prefix }}ApiError(init);
}
