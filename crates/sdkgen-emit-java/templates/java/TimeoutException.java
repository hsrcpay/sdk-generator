{{ header }}

package {{ package }};

/** The request took longer than the timeout. */
public final class TimeoutException extends ConnectionException {
    private static final long serialVersionUID = 1L;

    public TimeoutException(String message, Throwable cause) {
        super(message, cause);
    }

    public TimeoutException(String message, Throwable cause, String idempotencyKey) {
        super(message, cause, idempotencyKey);
    }
}
