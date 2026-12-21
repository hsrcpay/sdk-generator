{{ header }}

namespace {{ namespace }};

/**
 * The HTTP exchange of the last call of a client (`$client->getLastResponse()`).
 */
final class ApiResponse
{
    /**
     * @param array<string, list<string>> $headers
     */
    public function __construct(
        public readonly int $statusCode,
        public readonly array $headers,
        public readonly ?string $requestId,
        public readonly mixed $body,
    ) {
    }

    /** The first value of a response header (case-insensitive), or null. */
    public function header(string $name): ?string
    {
        foreach ($this->headers as $key => $values) {
            if (strcasecmp($key, $name) === 0) {
                return $values[0] ?? null;
            }
        }
        return null;
    }
}
