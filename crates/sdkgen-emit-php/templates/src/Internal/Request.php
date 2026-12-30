{{ header }}

namespace {{ namespace }}\Internal;

/**
 * One call, validated and split into query and body.
 *
 * @internal
 */
final class Request
{
    /**
     * @param array<string, mixed> $query
     */
    public function __construct(
        public readonly string $method,
        public readonly string $path,
        public readonly array $query = [],
        public readonly mixed $body = null,
        public readonly bool $hasBody = false,
        public readonly bool $idempotent = false,
        public readonly bool $retry = true,
        /** Timeout in seconds of an endpoint that needs another one than the SDK default. A timeout set by the caller wins. */
        public readonly ?float $timeout = null,
    ) {
    }

    /**
     * Validates the arguments of a call and splits them into query and body.
     *
     * @param array<array-key, mixed> $params
     * @param list<string> $queryFields
     * @param list<mixed>|null $bodyType
     */
    public static function prepare(
        string $method,
        string $path,
        array $params = [],
        ?string $model = null,
        string $label = '',
        array $queryFields = [],
        ?string $bodyWrapper = null,
        bool $emptyBody = false,
        bool $hasBody = false,
        mixed $body = null,
        ?array $bodyType = null,
        bool $idempotent = false,
        bool $retry = true,
        ?float $timeout = null,
    ): self {
        if ($model !== null) {
            Validator::validate($model, $params, $label);
        }
        if ($bodyType !== null) {
            Validator::check($bodyType, $body, $label);
        }
        $query = [];
        $rest = [];
        foreach ($params as $key => $value) {
            if (in_array($key, $queryFields, true)) {
                $query[(string) $key] = $value;
            } else {
                $rest[$key] = $value;
            }
        }
        if (!$hasBody) {
            if ($rest !== [] || $emptyBody) {
                $fields = $rest === [] ? new \stdClass() : ($model !== null ? Validator::jsonValue(['model', $model], $rest) : $rest);
                $body = $bodyWrapper !== null ? [$bodyWrapper => $fields] : $fields;
                $hasBody = true;
            }
        } elseif ($bodyType !== null) {
            $body = Validator::jsonValue($bodyType, $body);
        }
        return new self($method, $path, $query, $body, $hasBody, $idempotent, $retry, $timeout);
    }

    /** A path parameter, checked and percent-encoded. */
    public static function pathParam(string $value, string $name): string
    {
        if (trim($value) === '') {
            throw new \{{ namespace }}\Exception\ValidationException("{$name} argument", ["{$name} must be a non-empty string"]);
        }
        return rawurlencode($value);
    }

    /**
     * The same request for another page.
     */
    public function withPage(int $page): self
    {
        return new self($this->method, $this->path, [...$this->query, {{ page_param | php }} => $page], $this->body, $this->hasBody, $this->idempotent, $this->retry, $this->timeout);
    }
}
