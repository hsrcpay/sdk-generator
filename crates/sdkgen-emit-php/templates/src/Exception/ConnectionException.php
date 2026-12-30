{{ header }}

namespace {{ namespace }}\Exception;

/**
 * The request did not get an answer: DNS, connection, TLS or a dropped connection.
 */
class ConnectionException extends {{ prefix }}Exception
{
    public function __construct(
        string $message = '',
        int $code = 0,
        ?\Throwable $previous = null,
        /**
         * The idempotency key the call was sent with, if any. The API may have applied the call: repeat it with
         * `new RequestOptions(idempotencyKey: $error->idempotencyKey)`, so it is not applied twice.
         */
        public readonly ?string $idempotencyKey = null,
    ) {
        parent::__construct($message, $code, $previous);
    }
}
