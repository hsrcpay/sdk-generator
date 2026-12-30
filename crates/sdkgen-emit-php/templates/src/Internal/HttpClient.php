{{ header }}

namespace {{ namespace }}\Internal;

use GuzzleHttp\ClientInterface as GuzzleClient;
use GuzzleHttp\Exception\ConnectException;
use GuzzleHttp\Psr7\HttpFactory;
use Psr\Http\Client\ClientExceptionInterface;
use Psr\Http\Client\ClientInterface;
use Psr\Http\Message\RequestFactoryInterface;
use Psr\Http\Message\ResponseInterface;
use Psr\Http\Message\StreamFactoryInterface;
use {{ namespace }}\ApiResponse;
use {{ namespace }}\Exception\ApiException;
use {{ namespace }}\Exception\ConnectionException;
use {{ namespace }}\Exception\OutcomeUnknownException;
use {{ namespace }}\Exception\TimeoutException;
use {{ namespace }}\Exception\ValidationException;
use {{ namespace }}\RequestOptions;

/**
 * Sends requests: headers, retries with backoff, idempotency keys and error decoding.
 *
 * @internal
 *
 * @phpstan-type ClientOptions array{
 *     base_url?: string,
{% if access_tokens %}
 *     access_token?: string,
{% endif %}
 *     timeout?: float|int,
 *     max_retries?: int,
 *     retry_delay?: float|int,
{% if api_version.header %}
 *     api_version?: string,
{% endif %}
 *     headers?: array<string, string>,
 *     http_client?: ClientInterface,
 *     request_factory?: RequestFactoryInterface,
 *     stream_factory?: StreamFactoryInterface,
 * }
 */
final class HttpClient
{
    public const VERSION = {{ version | php }}; // x-release-please-version
    public const DEFAULT_BASE_URL = {{ project.base_url | php }};
{% if api_version.header %}
    public const API_VERSION = {{ api_version.value | php }};
{% endif %}
    public const DEFAULT_TIMEOUT = {{ timeout_s }};
    public const DEFAULT_MAX_RETRIES = {{ http.max_retries }};
    public const DEFAULT_RETRY_DELAY = {{ retry_delay_s }};
    private const MAX_BACKOFF = {{ max_backoff_s }};
    private const USER_AGENT = {{ (user_agent ~ "/") | php }} . self::VERSION;
    private const RETRYABLE_STATUS = {{ http.retry_statuses | php }};
    /** `error.code` of the 409 that says a request with the same idempotency key is still running. */
    private const KEY_IN_USE = {{ idempotency.in_use_code | php }};
    /** Methods that are safe to send twice. */
    private const SAFE_TO_REPEAT = ['GET', 'HEAD', 'OPTIONS', 'PUT', 'DELETE'];
{% if idempotency.auto %}
    /** Methods that get an idempotency key when the operation accepts one. */
    private const AUTO_IDEMPOTENT = {{ idempotency.methods | php }};
{% endif %}

    private readonly string $baseUrl;
    private readonly ?float $timeout;
    private readonly int $maxRetries;
    private readonly float $retryDelay;
{% if api_version.header %}
    private readonly string $apiVersion;
{% endif %}
    /** @var array<string, string> */
    private readonly array $headers;
    private readonly ClientInterface $client;
    private readonly RequestFactoryInterface $requestFactory;
    private readonly StreamFactoryInterface $streamFactory;
    private ?ApiResponse $lastResponse = null;

    /**
     * @param ClientOptions $options
     */
    public function __construct(public readonly string $apiKey, array $options = [])
    {
        $timeout = isset($options['timeout']) ? (float) $options['timeout'] : null;
        $maxRetries = $options['max_retries'] ?? self::DEFAULT_MAX_RETRIES;
        $issues = [];
        if ($timeout !== null && $timeout <= 0) {
            $issues[] = 'timeout must be greater than zero';
        }
        if ($maxRetries < 0) {
            $issues[] = 'max_retries must be a non-negative integer';
        }
        if ($issues !== []) {
            throw new ValidationException('client options', $issues);
        }
        $this->baseUrl = rtrim($options['base_url'] ?? self::DEFAULT_BASE_URL, '/');
        $this->timeout = $timeout;
        $this->maxRetries = $maxRetries;
        $this->retryDelay = (float) ($options['retry_delay'] ?? self::DEFAULT_RETRY_DELAY);
{% if api_version.header %}
        $this->apiVersion = $options['api_version'] ?? self::API_VERSION;
{% endif %}
        $this->headers = $options['headers'] ?? [];
        $factory = new HttpFactory();
        $this->client = $options['http_client'] ?? new \GuzzleHttp\Client(['http_errors' => false]);
        $this->requestFactory = $options['request_factory'] ?? $factory;
        $this->streamFactory = $options['stream_factory'] ?? $factory;
    }

    /** The HTTP exchange of the last call, or null before the first one. */
    public function lastResponse(): ?ApiResponse
    {
        return $this->lastResponse;
    }

    /** A new idempotency key: `{{ idempotency.key_prefix }}` + a random UUID. */
    public static function newIdempotencyKey(): string
    {
        $bytes = random_bytes(16);
        $bytes[6] = chr(ord($bytes[6]) & 0x0f | 0x40);
        $bytes[8] = chr(ord($bytes[8]) & 0x3f | 0x80);
        return {{ idempotency.key_prefix | php }} . vsprintf('%s%s-%s-%s-%s-%s%s%s', str_split(bin2hex($bytes), 4));
    }

    /** The `{{ data_field }}` of the answer. */
    public function data(Request $request, ?RequestOptions $options): mixed
    {
        $body = $this->send($request, $options)->body;
{% if data_field %}
        return is_array($body) ? ($body[{{ data_field | php }}] ?? null) : null;
{% else %}
        return $body;
{% endif %}
    }

    /** The whole answer. */
    public function raw(Request $request, ?RequestOptions $options): mixed
    {
        return $this->send($request, $options)->body;
    }

    public function void(Request $request, ?RequestOptions $options): void
    {
        $this->send($request, $options);
    }

    /**
     * One page of a list.
     *
     * @return array<array-key, mixed>
     */
    public function page(Request $request, ?RequestOptions $options): array
    {
        $body = $this->send($request, $options)->body;
        return is_array($body) ? $body : [];
    }

    public function send(Request $request, ?RequestOptions $options): ApiResponse
    {
        $options ??= new RequestOptions();
        $key = $this->idempotencyKey($request, $options);
        $retries = $this->retries($request, $key, $options);
        $timeout = $options->timeout ?? $this->timeout ?? $request->timeout ?? (float) self::DEFAULT_TIMEOUT;
        for ($attempt = 0; ; $attempt++) {
            try {
                $response = $this->transmit($this->build($request, $key, $options), $timeout, $key);
            } catch (ConnectionException $error) {
                if ($attempt >= $retries) {
                    throw $error;
                }
                $this->sleep($this->backoff($attempt, null));
                continue;
            }
            $conflict = $response->getStatusCode() === 409 ? $this->failure($response) : null;
            $keyInUse = $key !== null && $conflict?->errorCode === self::KEY_IN_USE;
            $wait = $this->shouldRetry($response, $attempt, $retries, $keyInUse);
            if ($wait === null) {
                if ($conflict !== null) {
                    throw $key !== null && $keyInUse ? new OutcomeUnknownException($key, $conflict) : $conflict;
                }
                return $this->parse($response);
            }
            $this->sleep($wait);
        }
    }

    private function idempotencyKey(Request $request, RequestOptions $options): ?string
    {
        if ($options->idempotencyKey !== null && $options->idempotencyKey !== '') {
            return $options->idempotencyKey;
        }
{% if idempotency.auto %}
        if ($request->idempotent && in_array($request->method, self::AUTO_IDEMPOTENT, true)) {
            return self::newIdempotencyKey();
        }
{% endif %}
        return null;
    }

    private function retries(Request $request, ?string $key, RequestOptions $options): int
    {
        if (!$request->retry) {
            return 0;
        }
        if (!in_array($request->method, self::SAFE_TO_REPEAT, true) && !($request->idempotent && $key !== null)) {
            return 0;
        }
        return $options->maxRetries ?? $this->maxRetries;
    }

    private function backoff(int $attempt, ?float $retryAfter): float
    {
        if ($retryAfter !== null) {
            return $retryAfter;
        }
        $jitter = random_int(0, 1_000_000) / 1_000_000 * $this->retryDelay;
        return min($this->retryDelay * (2 ** $attempt) + $jitter, self::MAX_BACKOFF);
    }

    /** The exception of a non-2xx answer, or null. */
    private function failure(ResponseInterface $response): ?ApiException
    {
        try {
            $this->parse($response);
            return null;
        } catch (ApiException $error) {
            return $error;
        }
    }

    /** The wait before the next attempt, or null when the response is final. */
    private function shouldRetry(ResponseInterface $response, int $attempt, int $retries, bool $keyInUse): ?float
    {
        if (!($keyInUse || in_array($response->getStatusCode(), self::RETRYABLE_STATUS, true)) || $attempt >= $retries) {
            return null;
        }
        $retryAfter = self::retryAfter($response);
        // A wait longer than the backoff cap (planned maintenance) is reported instead of slept through.
        if ($retryAfter !== null && $retryAfter > self::MAX_BACKOFF) {
            return null;
        }
        return $this->backoff($attempt, $retryAfter);
    }

    private function sleep(float $seconds): void
    {
        if ($seconds > 0) {
            usleep((int) round($seconds * 1_000_000));
        }
    }

    private function build(Request $request, ?string $key, RequestOptions $options): \Psr\Http\Message\RequestInterface
    {
        $url = $this->baseUrl . $request->path;
        $query = self::encodeQuery($request->query);
        if ($query !== '') {
            $url .= '?' . $query;
        }
        $psr = $this->requestFactory->createRequest($request->method, $url);
        $headers = [
            ...$this->headers,
            // An empty key sends no credential: endpoints that authenticate the call by its body.
            ...($this->apiKey === '' ? [] : [{{ auth.header | php }} => {{ auth_prefix | php }} . $this->apiKey]),
            'Accept' => 'application/json',
            'User-Agent' => self::USER_AGENT,
{% if api_version.header %}
            {{ api_version.header | php }} => $this->apiVersion,
{% endif %}
            ...$options->headers,
        ];
        if ($request->hasBody) {
            $headers['Content-Type'] = 'application/json';
            $body = $request->body === [] ? new \stdClass() : $request->body;
            $psr = $psr->withBody($this->streamFactory->createStream(json_encode($body, JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION)));
        }
        if ($key !== null) {
            $headers[{{ http.idempotency_header | php }}] = $key;
        }
        foreach ($headers as $name => $value) {
            $psr = $psr->withHeader($name, $value);
        }
        return $psr;
    }

    /**
     * Only null is left out: false is a filter of its own. Lists repeat the parameter.
     *
     * @param array<string, mixed> $query
     */
    private static function encodeQuery(array $query): string
    {
        $pairs = [];
        foreach ($query as $key => $value) {
            foreach (is_array($value) ? $value : [$value] as $entry) {
                $text = match (true) {
                    $entry === null => null,
                    $entry === true => 'true',
                    $entry === false => 'false',
                    is_string($entry) => $entry,
                    is_int($entry), is_float($entry) => (string) $entry,
                    $entry instanceof \DateTimeInterface => $entry->format(DATE_RFC3339),
                    default => json_encode($entry, JSON_THROW_ON_ERROR),
                };
                if ($text !== null) {
                    $pairs[] = rawurlencode($key) . '=' . rawurlencode($text);
                }
            }
        }
        return implode('&', $pairs);
    }

    private function transmit(\Psr\Http\Message\RequestInterface $request, float $timeout, ?string $key): ResponseInterface
    {
        try {
            if ($this->client instanceof GuzzleClient) {
                return $this->client->send($request, ['timeout' => $timeout, 'http_errors' => false]);
            }
            return $this->client->sendRequest($request);
        } catch (ConnectException $error) {
            $context = $error->getHandlerContext();
            if (($context['errno'] ?? null) === 28) {
                throw new TimeoutException("Request timed out after {$timeout} seconds", 0, $error, $key);
            }
            throw new ConnectionException($error->getMessage(), 0, $error, $key);
        } catch (ClientExceptionInterface $error) {
            throw new ConnectionException($error->getMessage(), 0, $error, $key);
        }
    }

    /** `Retry-After` in seconds (delta-seconds or HTTP date). */
    private static function retryAfter(ResponseInterface $response): ?float
    {
        $raw = trim($response->getHeaderLine('Retry-After'));
        if ($raw === '') {
            return null;
        }
        if (is_numeric($raw)) {
            $seconds = (float) $raw;
            return $seconds >= 0 ? $seconds : null;
        }
        $date = strtotime($raw);
        return $date === false ? null : max(0.0, (float) ($date - time()));
    }

    private function parse(ResponseInterface $response): ApiResponse
    {
        $status = $response->getStatusCode();
        $requestId = $response->getHeaderLine({{ http.request_id_header | php }});
        $requestId = $requestId === '' ? null : $requestId;
        /** @var array<string, list<string>> $headers */
        $headers = $response->getHeaders();
        $text = (string) $response->getBody();
        $success = $status >= 200 && $status < 300;
        $body = null;
        if ($text !== '') {
            try {
                $body = json_decode($text, true, 512, JSON_THROW_ON_ERROR);
            } catch (\JsonException $error) {
                if ($success) {
                    throw new ConnectionException('Response body is not valid JSON', 0, $error);
                }
                $body = substr($text, 0, 200);
            }
        }
        $this->lastResponse = new ApiResponse($status, $headers, $requestId, $body);
        if (!$success) {
            throw ApiException::fromResponse($status, $body ?? $response->getReasonPhrase(), $requestId, self::retryAfter($response), $headers);
        }
        return $this->lastResponse;
    }
}
