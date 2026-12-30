{{ header }}

package {{ package }};

import java.util.Optional;

/** The request did not get an answer: DNS, connection, TLS or a dropped connection. */
public class ConnectionException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    private final String idempotencyKey;

    public ConnectionException(String message, Throwable cause) {
        this(message, cause, null);
    }

    public ConnectionException(String message, Throwable cause, String idempotencyKey) {
        super(message, cause);
        this.idempotencyKey = idempotencyKey;
    }

    /**
     * The idempotency key the call was sent with, if any. The API may have applied the call: repeat it with this key in
     * {@link RequestOptions.Builder#idempotencyKey(String)}, so it is not applied twice.
     */
    public Optional<String> idempotencyKey() {
        return Optional.ofNullable(idempotencyKey);
    }
}
