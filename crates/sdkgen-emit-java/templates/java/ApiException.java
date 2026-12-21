{{ header }}

package {{ package }};

import com.fasterxml.jackson.databind.JsonNode;
import java.net.http.HttpHeaders;
import java.time.Duration;
import java.util.Optional;

/**
 * A non-2xx answer of the API. Catch a subclass ({% for c in error_classes %}{% if not loop.first %}, {% endif %}{{ c.name }}{% endfor %}) or this class.
 */
public class ApiException extends {{ prefix }}Exception {
    private static final long serialVersionUID = 1L;

    private final int status;
    private final String type;
    private final String errorCode;
    private final String param;
    private final transient JsonNode details;
    private final transient JsonNode body;
    private final String requestId;
    private final Duration retryAfter;
    private final transient HttpHeaders headers;

    public ApiException(String message, int status, String type, String errorCode, String param, JsonNode details,
            JsonNode body, String requestId, Duration retryAfter, HttpHeaders headers) {
        super(requestId == null ? message : message + " (request " + requestId + ")");
        this.status = status;
        this.type = type;
        this.errorCode = errorCode;
        this.param = param;
        this.details = details;
        this.body = body;
        this.requestId = requestId;
        this.retryAfter = retryAfter;
        this.headers = headers;
    }

    /** The HTTP status. */
    public int status() {
        return status;
    }

    /** Error category from {@code error.type} ({@code invalid_request}, {@code card_error}, ...). */
    public Optional<String> type() {
        return Optional.ofNullable(type);
    }

    /** Machine-readable reason from {@code error.code}; compare with the {@link ErrorCode} constants. */
    public Optional<String> errorCode() {
        return Optional.ofNullable(errorCode);
    }

    /** The request field the error is about. */
    public Optional<String> param() {
        return Optional.ofNullable(param);
    }

    public Optional<JsonNode> details() {
        return Optional.ofNullable(details);
    }

    /** The decoded response body. */
    public Optional<JsonNode> body() {
        return Optional.ofNullable(body);
    }

    /** The {@code {{ http.request_id_header }}} of the request. Include it when you contact support. */
    public Optional<String> requestId() {
        return Optional.ofNullable(requestId);
    }

    /** The {@code Retry-After} response header. */
    public Optional<Duration> retryAfter() {
        return Optional.ofNullable(retryAfter);
    }

    public HttpHeaders headers() {
        return headers;
    }

    /** The stable category of the error. */
    public ErrorKind kind() {
        if (status == 401) {
            return ErrorKind.AUTHENTICATION;
        }
        if (status == 403) {
            return ErrorKind.PERMISSION;
        }
        if (status == 404) {
            return ErrorKind.NOT_FOUND;
        }
        if (status == 409) {
            return ErrorKind.CONFLICT;
        }
        if (status == 429) {
            return ErrorKind.RATE_LIMITED;
        }
        if (status >= 500) {
            return ErrorKind.SERVER;
        }
        return status >= 400 ? ErrorKind.INVALID_REQUEST : ErrorKind.UNKNOWN;
    }

    /**
     * Builds the exception of a failed response. Reads {@code {"error": {"type", "code", "message", "param",
     * "request_id"}}}, and also the older shapes ({@code error.details.code}, a bare {@code {"code", "field"}}, or
     * {@code error} as a string).
     */
    static ApiException of(int status, JsonNode body, String requestId, Duration retryAfter, HttpHeaders headers) {
        JsonNode record = body != null && body.isObject() ? body : null;
        JsonNode err = record != null && record.path("error").isObject() ? record.get("error") : null;
        JsonNode details = err != null ? err.get("details") : null;
        JsonNode detail = details != null && details.isObject() ? details : null;
        String errorCode = first(text(err, "code"), text(detail, "code"), text(record, "code"));
        String param = first(text(err, "param"), text(detail, "field"), text(record, "field"));
        String bare = body != null && body.isTextual() && !body.asText().isEmpty() ? body.asText() : null;
        String message = first(text(err, "message"), text(record, "message"), text(record, "error"), bare, errorCode);
        if (message == null) {
            message = "Request failed with status " + status;
        }
        String type = text(err, "type");
        String id = first(text(err, "request_id"), requestId);
{% for c in error_classes %}
        if ({{ c.test }}) {
            return new {{ c.name }}(message, status, type, errorCode, param, details, body, id, retryAfter, headers);
        }
{% endfor %}
        return new ApiException(message, status, type, errorCode, param, details, body, id, retryAfter, headers);
    }

    private static String text(JsonNode node, String field) {
        if (node == null) {
            return null;
        }
        JsonNode value = node.get(field);
        return value != null && value.isTextual() && !value.asText().isEmpty() ? value.asText() : null;
    }

    private static String first(String... values) {
        for (String value : values) {
            if (value != null) {
                return value;
            }
        }
        return null;
    }
}
