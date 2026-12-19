{{ header }}
import { z } from "zod";
{{ shared_types }}
/** Non-empty resource id. */
export const IdSchema = z.string().min(1);

export const MAX_METADATA_KEYS = 100;

export const MetadataSchema = z
  .record(z.string(), z.unknown())
  .refine((value) => Object.keys(value).length <= MAX_METADATA_KEYS, `must not exceed ${MAX_METADATA_KEYS} key-value pairs`);
export type Metadata = z.infer<typeof MetadataSchema>;

/** ISO-8601 timestamp as serialized by the API. */
export const InstantSchema = z.string();

/** Minor units (cents), integer. */
export const MinorAmountSchema = z.number().int();

export const PageParamsSchema = z.strictObject({
  page: z.number().int().positive().optional(),
  limit: z.number().int().positive().optional(),
});

/** Envelope of a paginated list endpoint: the items in `data`{% for f in page_fields %}, `{{ f }}`{% endfor %}. */
export type Page<T> = { data: T[]{% for f in page_fields %}; {{ f }}: number{% endfor %} };

/** Per-call overrides accepted by every method. */
export type RequestOptions = {
  signal?: AbortSignal;
  timeoutMs?: number;
  /** Retry budget for this call; defaults to the client setting. */
  maxRetries?: number;
  /** Extra headers for this call. */
  headers?: Record<string, string>;
};

export type MutationOptions = RequestOptions & {
  /**
   * Sent as `{{ http.idempotency_header }}`.
{% if idempotency.auto %}
   * The SDK creates one for every {{ idempotency.methods | join("/") }} call when you give none,
   * and reuses it on retries, so a retried call is applied once.
{% else %}
   * Only calls the API marks idempotent are retried with it.
{% endif %}
   */
  idempotencyKey?: string;
};
