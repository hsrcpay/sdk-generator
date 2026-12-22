{{ header }}

namespace {{ namespace }};

use {{ namespace }}\Exception\ValidationException;

/**
 * Kinds of API keys, and the checks a client runs on its key.
 */
final class KeyKind
{
{% for k in keys %}
    public const {{ k.const }} = {{ k.name | php }};
{% endfor %}

    /** The environment variable the server-side clients read when no key is given. */
    public const API_KEY_ENV = {{ project.api_key_env | php }};

    /** The API recognises a key by its prefix appearing within its first {{ auth.prefix_window }} characters. */
    private const PREFIX_WINDOW = {{ auth.prefix_window }};

    private const PREFIXES = [
{% for k in keys %}
        {{ k.name | php }} => {{ k.prefixes | php }},
{% endfor %}
    ];

    private const EXAMPLES = [
{% for k in keys %}
        {{ k.name | php }} => {{ k.example | php }},
{% endfor %}
    ];

    private const CLIENT_FOR_KEY = [
{% for k in keys %}{% if k.client %}
        {{ k.name | php }} => {{ k.client | php }},
{% endif %}{% endfor %}
    ];

    private const BROWSER_SAFE = [{% for k in keys %}{% if k.browser_safe %}{{ k.name | php }}, {% endif %}{% endfor %}];

    /** The kind of a key (a constant of this class), or null when no known prefix appears. */
    public static function detect(string $apiKey): ?string
    {
        $head = substr($apiKey, 0, self::PREFIX_WINDOW);
        foreach (self::PREFIXES as $kind => $prefixes) {
            foreach ($prefixes as $prefix) {
                if (str_contains($head, $prefix)) {
                    return $kind;
                }
            }
        }
        return null;
    }
{% if auth.test_marker %}

    /** Sandbox keys carry `{{ auth.test_marker }}`; the API resolves the sandbox from the key itself. */
    public static function isTestKey(string $apiKey): bool
    {
        return str_contains($apiKey, {{ auth.test_marker | php }});
    }
{% endif %}

    /**
     * The trimmed key, after checking that it is present and of the expected kind.
     *
     * @internal
     */
    public static function resolve(?string $apiKey, ?string $expected, string $client, string $option, bool $fromEnv): string
    {
        if ($apiKey === null && $fromEnv) {
            $env = getenv(self::API_KEY_ENV);
            $apiKey = is_string($env) ? $env : null;
        }
        if ($apiKey === null || trim($apiKey) === '') {
            $hint = $fromEnv ? ' (or set ' . self::API_KEY_ENV . ')' : '';
            throw new ValidationException("{$client} arguments", ["{$option} is required{$hint}"]);
        }
        $key = trim($apiKey);
        if ($expected !== null) {
            $kind = self::detect($key);
            if ($kind !== $expected) {
                throw new ValidationException("{$client} arguments", [self::mismatch($client, $expected, $kind)]);
            }
        }
        return $key;
    }

{% if access_tokens %}
    /**
     * The trimmed OAuth access token, after checking that it is present and not an API key.
     *
     * @internal
     */
    public static function accessToken(string $token, string $client): string
    {
        $token = trim($token);
        if ($token === '') {
            throw new ValidationException("{$client} arguments", ['accessToken is required']);
        }
        if (self::detect($token) !== null) {
            throw new ValidationException("{$client} arguments", ['accessToken is an API key: pass it to the constructor']);
        }
        return $token;
    }

{% endif %}
    private static function mismatch(string $client, string $expected, ?string $actual): string
    {
        $example = self::EXAMPLES[$expected] ?? '';
        if ($actual === null) {
            return "{$client} needs a {$expected} API key ({$example})";
        }
        if (in_array($expected, self::BROWSER_SAFE, true) && !in_array($actual, self::BROWSER_SAFE, true)) {
            return "{$client} needs a {$expected} key ({$example}). Never use a {$actual} key in client-side code.";
        }
        $other = self::CLIENT_FOR_KEY[$actual] ?? null;
        $use = $other !== null ? ": use {$other}" : '';
        return "{$client} needs a {$expected} key ({$example}). This is a {$actual} key{$use}.";
    }
}
