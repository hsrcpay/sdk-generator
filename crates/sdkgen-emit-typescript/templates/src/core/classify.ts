{{ header }}
import {
  {{ prefix }}AbortError,
  {{ prefix }}ApiError,
  {{ prefix }}ConnectionError,
  {{ prefix }}OutcomeUnknownError,
  {{ prefix }}ResponseError,
  {{ prefix }}TimeoutError,
  {{ prefix }}ValidationError,
} from "./errors";

export const ErrorKind = {
  /** Arguments rejected on the client before any request was sent. */
  VALIDATION: "validation",
  /** The API rejected the request as malformed or semantically invalid (400, 422 and other unlisted 4xx). */
  INVALID_REQUEST: "invalid_request",
  /** Missing, invalid or expired API key (401). */
  AUTHENTICATION: "authentication",
  /** The key is valid but not allowed to do this (403). */
  PERMISSION: "permission",
  NOT_FOUND: "not_found",
  /** The resource state forbids the operation (409). */
  CONFLICT: "conflict",
  RATE_LIMITED: "rate_limited",
  /** The API failed (5xx). */
  SERVER: "server",
  /** No usable response: DNS, socket, TLS or a body that is not JSON. */
  NETWORK: "network",
  TIMEOUT: "timeout",
  /** A request with the same idempotency key is still running. Repeat the call with that key only. */
  OUTCOME_UNKNOWN: "outcome_unknown",
  /** The caller aborted through `signal`. */
  ABORTED: "aborted",
  /** `validateResponses` is on and the reply does not match the SDK schema. */
  RESPONSE_MISMATCH: "response_mismatch",
  UNKNOWN: "unknown",
} as const;
export type ErrorKind = (typeof ErrorKind)[keyof typeof ErrorKind];

export type ErrorClassification = {
  kind: ErrorKind;
  /** Whether repeating the same call can succeed without changing it. */
  retryable: boolean;
  /** HTTP status, for API errors. */
  status?: number;
  /** Machine-readable refusal code, when the API sent one. */
  errorCode?: string;
};

const RETRYABLE_STATUS = new Set([{{ http.retry_statuses | join(", ") }}]);

function classifyStatus(status: number): ErrorKind {
  if (status === 401) return ErrorKind.AUTHENTICATION;
  if (status === 403) return ErrorKind.PERMISSION;
  if (status === 404) return ErrorKind.NOT_FOUND;
  if (status === 409) return ErrorKind.CONFLICT;
  if (status === 429) return ErrorKind.RATE_LIMITED;
  if (status >= 500) return ErrorKind.SERVER;
  if (status >= 400) return ErrorKind.INVALID_REQUEST;
  return ErrorKind.UNKNOWN;
}

/** Maps anything thrown by the SDK to a stable category plus a retry hint. Never throws. */
export function classifyError(error: unknown): ErrorClassification {
  if (error instanceof {{ prefix }}ApiError) {
    return {
      kind: classifyStatus(error.status),
      retryable: RETRYABLE_STATUS.has(error.status),
      status: error.status,
      ...(error.errorCode ? { errorCode: error.errorCode } : {}),
    };
  }
  if (error instanceof {{ prefix }}TimeoutError) return { kind: ErrorKind.TIMEOUT, retryable: true };
  if (error instanceof {{ prefix }}ConnectionError) return { kind: ErrorKind.NETWORK, retryable: true };
  if (error instanceof {{ prefix }}OutcomeUnknownError) return { kind: ErrorKind.OUTCOME_UNKNOWN, retryable: false };
  if (error instanceof {{ prefix }}AbortError) return { kind: ErrorKind.ABORTED, retryable: false };
  if (error instanceof {{ prefix }}ValidationError) return { kind: ErrorKind.VALIDATION, retryable: false };
  if (error instanceof {{ prefix }}ResponseError) return { kind: ErrorKind.RESPONSE_MISMATCH, retryable: false };
  return { kind: ErrorKind.UNKNOWN, retryable: false };
}

export const isRetryableError = (error: unknown): boolean => classifyError(error).retryable;
export const isErrorKind = (error: unknown, kind: ErrorKind): boolean => classifyError(error).kind === kind;
