{{ header }}

package {{ package }};

/** Stable categories of the exceptions this SDK throws, for logs and retry decisions. */
public enum ErrorKind {
    VALIDATION,
    INVALID_REQUEST,
    AUTHENTICATION,
    PERMISSION,
    NOT_FOUND,
    CONFLICT,
    RATE_LIMITED,
    SERVER,
    NETWORK,
    TIMEOUT,
    /** A request with the same idempotency key is still running. Repeat the call with that key only. */
    OUTCOME_UNKNOWN,
    WEBHOOK_SIGNATURE,
    UNKNOWN;

    /** The category of any exception. */
    public static ErrorKind of(Throwable error) {
        if (error instanceof ApiException api) {
            return api.kind();
        }
        if (error instanceof TimeoutException) {
            return TIMEOUT;
        }
        if (error instanceof ConnectionException) {
            return NETWORK;
        }
        if (error instanceof OutcomeUnknownException) {
            return OUTCOME_UNKNOWN;
        }
        if (error instanceof ValidationException) {
            return VALIDATION;
        }
        if (error instanceof WebhookSignatureException) {
            return WEBHOOK_SIGNATURE;
        }
        return UNKNOWN;
    }

    /** Whether trying the same call again later can succeed. */
    public static boolean isRetryable(Throwable error) {
        ErrorKind kind = of(error);
        return kind == RATE_LIMITED || kind == SERVER || kind == NETWORK || kind == TIMEOUT;
    }
}
