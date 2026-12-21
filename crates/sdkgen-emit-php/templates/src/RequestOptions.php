{{ header }}

namespace {{ namespace }};

/**
 * Per-call settings. Unset values fall back to the client's.
 */
final class RequestOptions
{
    /**
     * @param array<string, string> $headers extra headers, sent after the defaults
     */
    public function __construct(
        public readonly ?float $timeout = null,
        public readonly ?int $maxRetries = null,
        public readonly array $headers = [],
        public readonly ?string $idempotencyKey = null,
    ) {
    }
}
