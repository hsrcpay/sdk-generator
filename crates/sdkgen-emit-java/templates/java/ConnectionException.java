{{ header }}

package {{ package }};

/** The request did not get an answer: DNS, connection, TLS or a dropped connection. */
public class ConnectionException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    public ConnectionException(String message, Throwable cause) {
        super(message, cause);
    }
}
