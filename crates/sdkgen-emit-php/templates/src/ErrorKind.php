{{ header }}

namespace {{ namespace }};

use {{ namespace }}\Exception\ApiException;
use {{ namespace }}\Exception\ConnectionException;
use {{ namespace }}\Exception\OutcomeUnknownException;
use {{ namespace }}\Exception\TimeoutException;
use {{ namespace }}\Exception\ValidationException;
use {{ namespace }}\Exception\WebhookSignatureException;

/**
 * Stable categories of the exceptions this SDK throws, for logs and retry decisions.
 */
final class ErrorKind
{
    public const VALIDATION = 'validation';
    public const INVALID_REQUEST = 'invalid_request';
    public const AUTHENTICATION = 'authentication';
    public const PERMISSION = 'permission';
    public const NOT_FOUND = 'not_found';
    public const CONFLICT = 'conflict';
    public const RATE_LIMITED = 'rate_limited';
    public const SERVER = 'server';
    public const NETWORK = 'network';
    public const TIMEOUT = 'timeout';
    /** A request with the same idempotency key is still running. Repeat the call with that key only. */
    public const OUTCOME_UNKNOWN = 'outcome_unknown';
    public const WEBHOOK_SIGNATURE = 'webhook_signature';
    public const UNKNOWN = 'unknown';

    /** The category of any exception. */
    public static function of(\Throwable $error): string
    {
        return match (true) {
            $error instanceof ApiException => $error->kind(),
            $error instanceof TimeoutException => self::TIMEOUT,
            $error instanceof ConnectionException => self::NETWORK,
            $error instanceof OutcomeUnknownException => self::OUTCOME_UNKNOWN,
            $error instanceof ValidationException => self::VALIDATION,
            $error instanceof WebhookSignatureException => self::WEBHOOK_SIGNATURE,
            default => self::UNKNOWN,
        };
    }

    /** Whether trying the same call again later can succeed. */
    public static function isRetryable(\Throwable $error): bool
    {
        return in_array(self::of($error), [self::RATE_LIMITED, self::SERVER, self::NETWORK, self::TIMEOUT], true);
    }
}
