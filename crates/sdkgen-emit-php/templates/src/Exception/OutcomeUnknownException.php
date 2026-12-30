{{ header }}

namespace {{ namespace }}\Exception;

/**
 * The API is still working on an earlier request with this idempotency key, so nobody knows yet whether the call went
 * through. It is not a refusal: a new call without the key can apply the change twice. Repeat the call with
 * `new RequestOptions(idempotencyKey: $error->idempotencyKey)` to get the outcome.
 */
final class OutcomeUnknownException extends {{ prefix }}Exception
{
    public function __construct(
        public readonly string $idempotencyKey,
        /** The API's last answer. */
        public readonly ApiException $apiError,
    ) {
        parent::__construct(
            "The outcome is not known yet: a request with idempotency key {$idempotencyKey} is still running. Repeat the call with the same key.",
            0,
            $apiError,
        );
    }
}
