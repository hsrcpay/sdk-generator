{{ header }}

package {{ package }};

/** A webhook signature is missing, malformed, too old or does not match. */
public final class WebhookSignatureException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    public WebhookSignatureException(String message) {
        super(message);
    }
}
