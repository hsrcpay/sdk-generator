{{ header }}

namespace {{ namespace }}\Exception;

use {{ namespace }}\ErrorKind;

/**
 * A non-2xx answer of the API. Catch a subclass ({% for c in error_classes %}{% if not loop.first %}, {% endif %}{{ c.name }}{% endfor %}) or this class.
 */
class ApiException extends {{ prefix }}Exception
{
    /**
     * @param array<string, list<string>> $headers
     */
    public function __construct(
        string $message,
        public readonly int $status,
        /** Error category from `error.type` (`invalid_request`, `card_error`, ...). */
        public readonly ?string $type = null,
        /** Machine-readable reason from `error.code`; compare with the ErrorCode constants. */
        public readonly ?string $errorCode = null,
        /** The request field the error is about. */
        public readonly ?string $param = null,
        public readonly mixed $details = null,
        public readonly mixed $body = null,
        /** The `{{ http.request_id_header }}` of the request. Include it when you contact support. */
        public readonly ?string $requestId = null,
        /** The `Retry-After` response header, in seconds. */
        public readonly ?float $retryAfter = null,
        public readonly array $headers = [],
    ) {
        parent::__construct($message . ($requestId !== null ? " (request {$requestId})" : ''), $status);
    }

    /**
     * Builds the exception of a failed response. Reads `{"error": {"type", "code", "message", "param", "request_id"}}`,
     * and also the older shapes (`error.details.code`, a bare `{"code", "field"}`, or `error` as a string).
     *
     * @param array<string, list<string>> $headers
     */
    public static function fromResponse(int $status, mixed $body, ?string $requestId, ?float $retryAfter, array $headers): self
    {
        $record = is_array($body) ? $body : [];
        $err = isset($record['error']) && is_array($record['error']) ? $record['error'] : [];
        $details = $err['details'] ?? null;
        $detail = is_array($details) ? $details : [];
        $errorCode = self::text($err['code'] ?? null) ?? self::text($detail['code'] ?? null) ?? self::text($record['code'] ?? null);
        $param = self::text($err['param'] ?? null) ?? self::text($detail['field'] ?? null) ?? self::text($record['field'] ?? null);
        $message = self::text($err['message'] ?? null)
            ?? self::text($record['message'] ?? null)
            ?? self::text($record['error'] ?? null)
            ?? (is_array($body) ? null : self::text($body))
            ?? $errorCode
            ?? "Request failed with status {$status}";
        $class = self::classFor($status);
        return new $class(
            $message,
            $status,
            self::text($err['type'] ?? null),
            $errorCode,
            $param,
            $details,
            $body,
            self::text($err['request_id'] ?? null) ?? $requestId,
            $retryAfter,
            $headers,
        );
    }

    /** The stable category of the error. */
    public function kind(): string
    {
        return match (true) {
            $this->status === 401 => ErrorKind::AUTHENTICATION,
            $this->status === 403 => ErrorKind::PERMISSION,
            $this->status === 404 => ErrorKind::NOT_FOUND,
            $this->status === 409 => ErrorKind::CONFLICT,
            $this->status === 429 => ErrorKind::RATE_LIMITED,
            $this->status >= 500 => ErrorKind::SERVER,
            $this->status >= 400 => ErrorKind::INVALID_REQUEST,
            default => ErrorKind::UNKNOWN,
        };
    }

    /** @return class-string<ApiException> */
    private static function classFor(int $status): string
    {
{% for c in error_classes %}
        if ({{ c.test }}) {
            return {{ c.name }}::class;
        }
{% endfor %}
        return self::class;
    }

    private static function text(mixed $value): ?string
    {
        return is_string($value) && $value !== '' ? $value : null;
    }
}
