{{ header }}

package {{ package }};

/** Base of every exception this SDK throws. */
public class {{ prefix }}Exception extends RuntimeException {
    private static final long serialVersionUID = 1L;

    public {{ prefix }}Exception(String message) {
        super(message);
    }

    public {{ prefix }}Exception(String message, Throwable cause) {
        super(message, cause);
    }
}
