{{ header }}

package {{ package }};

/**
 * The API is still working on an earlier request with this idempotency key, so nobody knows yet whether the call went
 * through. It is not a refusal: a new call without the key can apply the change twice. Repeat the call with
 * {@link RequestOptions.Builder#idempotencyKey(String)} and {@link #idempotencyKey()} to get the outcome.
 */
public final class OutcomeUnknownException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    private final String idempotencyKey;

    /** {@code cause} is the API's last answer. */
    public OutcomeUnknownException(String idempotencyKey, ApiException cause) {
        super("The outcome is not known yet: a request with idempotency key " + idempotencyKey
                + " is still running. Repeat the call with the same key.", cause);
        this.idempotencyKey = idempotencyKey;
    }

    /** The key to repeat the call with. */
    public String idempotencyKey() {
        return idempotencyKey;
    }
}
