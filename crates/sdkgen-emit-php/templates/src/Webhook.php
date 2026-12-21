{{ header }}

namespace {{ namespace }};

use {{ namespace }}\Exception\{{ prefix }}Exception;
use {{ namespace }}\Exception\WebhookSignatureException;

/**
 * Webhook signature verification. Accepted formats, in order:
 *
{% for s in webhooks.schemes %}
{% if s == "timestamped" %}
 * - `t=<unix seconds>,v1=<hex>`: HMAC-SHA256 of `<t>.<body>`, at most `tolerance` seconds old; several `v1=` are allowed.
{% elif s == "hex" %}
 * - `sha256=<hex>`: HMAC-SHA256 of the body.
{% endif %}
{% endfor %}
 */
final class Webhook
{
    /** Headers that carry the signature of a delivery, in the order they are read. */
    public const SIGNATURE_HEADERS = {{ webhooks.headers | php }};

    /** Largest accepted age of a timestamped signature, in seconds. */
    public const DEFAULT_TOLERANCE = {{ webhooks.tolerance_seconds }};

    /**
     * Checks the signature of a delivery. `$payload` is the raw request body, exactly as received. `$signature` is the
     * signature header value or the request headers. Several secrets are accepted while you rotate them.
     *
     * @param string|array<string, string|list<string>>|null $signature
     * @param string|list<string> $secret
     * @throws WebhookSignatureException when the signature does not verify
     */
    public static function verifySignature(
        string $payload,
        string|array|null $signature,
        string|array $secret,
        ?int $tolerance = null,
        ?int $now = null,
    ): void {
        $header = self::header($signature);
        if ($header === null) {
            throw new WebhookSignatureException('Missing webhook signature header');
        }
        $secrets = is_string($secret) ? [$secret] : $secret;
        if ($secrets === [] || in_array('', $secrets, true)) {
            throw new WebhookSignatureException('A webhook signing secret is required');
        }
{% if "timestamped" in webhooks.schemes %}
        $timestamp = null;
        $signatures = [];
        foreach (explode(',', $header) as $part) {
            $pair = explode('=', trim($part), 2);
            if ($pair[0] === 't' && count($pair) === 2) {
                $timestamp ??= $pair[1];
            } elseif ($pair[0] === 'v1') {
                $signatures[] = $pair[1] ?? '';
            }
        }
        if ($timestamp !== null && $signatures !== []) {
            if (preg_match('/^-?\d+$/', $timestamp) !== 1) {
                throw new WebhookSignatureException('Malformed webhook signature timestamp');
            }
            $current = $now ?? time();
            if (abs($current - (int) $timestamp) > ($tolerance ?? self::DEFAULT_TOLERANCE)) {
                throw new WebhookSignatureException('Webhook signature timestamp is outside the tolerance');
            }
            foreach ($secrets as $key) {
                $expected = hash_hmac('sha256', $timestamp . '.' . $payload, $key);
                foreach ($signatures as $candidate) {
                    if (hash_equals($expected, $candidate)) {
                        return;
                    }
                }
            }
            throw new WebhookSignatureException('Webhook signature does not match the payload');
        }
{% endif %}
{% if "hex" in webhooks.schemes %}
        if (str_starts_with($header, 'sha256=')) {
            foreach ($secrets as $key) {
                if (hash_equals('sha256=' . hash_hmac('sha256', $payload, $key), $header)) {
                    return;
                }
            }
            throw new WebhookSignatureException('Webhook signature does not match the payload');
        }
{% endif %}
        throw new WebhookSignatureException('Unrecognized webhook signature format');
    }

    /**
     * Verifies the signature, then parses the body.
     *
     * @param string|array<string, string|list<string>>|null $signature
     * @param string|list<string> $secret
     * @return array<string, mixed>
     * @throws WebhookSignatureException when the signature does not verify
     * @throws {{ prefix }}Exception when the body is not a JSON object
     */
    public static function constructEvent(
        string $payload,
        string|array|null $signature,
        string|array $secret,
        ?int $tolerance = null,
        ?int $now = null,
    ): array {
        self::verifySignature($payload, $signature, $secret, $tolerance, $now);
        try {
            $event = json_decode($payload, true, 512, JSON_THROW_ON_ERROR);
        } catch (\JsonException $error) {
            throw new {{ prefix }}Exception('Webhook body is not valid JSON', 0, $error);
        }
        if (!is_array($event) || ($event !== [] && array_is_list($event))) {
            throw new {{ prefix }}Exception('Webhook body is not a JSON object');
        }
        /** @var array<string, mixed> $event */
        return $event;
    }

    /**
     * @param string|array<string, string|list<string>>|null $signature
     */
    private static function header(string|array|null $signature): ?string
    {
        if ($signature === null || $signature === '') {
            return null;
        }
        if (is_string($signature)) {
            return $signature;
        }
        $lowered = array_change_key_case($signature, CASE_LOWER);
        foreach (self::SIGNATURE_HEADERS as $name) {
            $value = $lowered[strtolower($name)] ?? null;
            $first = is_array($value) ? ($value[0] ?? null) : $value;
            if (is_string($first) && $first !== '') {
                return $first;
            }
        }
        return null;
    }
}
