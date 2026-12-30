{{ header }}

package {{ package }};

import com.fasterxml.jackson.core.JsonProcessingException;
import com.fasterxml.jackson.databind.JsonNode;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** One call, validated and split into query and body. */
final class Request {
    final String method;
    final String path;
    final Map<String, Object> query;
    final Object body;
    final boolean hasBody;
    final boolean idempotent;
    final boolean retry;
    /** Timeout of an endpoint that needs another one than the SDK default, or null. A timeout set by the caller wins. */
    final Duration timeout;

    private Request(String method, String path, Map<String, Object> query, Object body, boolean hasBody,
            boolean idempotent, boolean retry, Duration timeout) {
        this.method = method;
        this.path = path;
        this.query = query;
        this.body = body;
        this.hasBody = hasBody;
        this.idempotent = idempotent;
        this.retry = retry;
        this.timeout = timeout;
    }

    static Builder to(String method, String path) {
        return new Builder(method, path);
    }

    /** A path parameter, checked and percent-encoded. */
    static String pathParam(String value, String name) {
        if (value == null || value.isBlank()) {
            throw new ValidationException(name + " argument", List.of(name + " must be a non-empty string"));
        }
        return URLEncoder.encode(value, StandardCharsets.UTF_8).replace("+", "%20");
    }

    /** The same request for another page. */
    Request withPage(long page) {
        Map<String, Object> next = new LinkedHashMap<>(query);
        next.put({{ page_param | tojson }}, page);
        return new Request(method, path, next, body, hasBody, idempotent, retry, timeout);
    }

    static final class Builder {
        private final String method;
        private final String path;
        private Params params;
        private String model;
        private String label = "";
        private List<String> queryFields = List.of();
        private String bodyWrapper;
        private boolean emptyBody;
        private boolean hasBody;
        private Object body;
        private String bodyType;
        private boolean idempotent;
        private boolean retry = true;
        private Duration timeout;

        private Builder(String method, String path) {
            this.method = method;
            this.path = path;
        }

        Builder params(Params params, String model, String label) {
            this.params = params;
            this.model = model;
            this.label = label;
            return this;
        }

        Builder query(String... fields) {
            this.queryFields = List.of(fields);
            return this;
        }

        Builder bodyWrapper(String bodyWrapper) {
            this.bodyWrapper = bodyWrapper;
            return this;
        }

        Builder emptyBody() {
            this.emptyBody = true;
            return this;
        }

        /** A body sent as is, checked against {@code bodyType} (a JSON type spec, see {@link Validator}). */
        Builder body(Object body, String bodyType, String label) {
            this.hasBody = true;
            this.body = body;
            this.bodyType = bodyType;
            this.label = label;
            return this;
        }

        Builder idempotent() {
            this.idempotent = true;
            return this;
        }

        Builder noRetry() {
            this.retry = false;
            return this;
        }

        Builder timeoutMillis(long timeoutMillis) {
            this.timeout = Duration.ofMillis(timeoutMillis);
            return this;
        }

        Request build() {
            Map<String, Object> given = params == null ? Map.of() : params.toMap();
            if (model != null) {
                Validator.validate(model, HttpTransport.MAPPER.valueToTree(given), label);
            }
            if (hasBody && body == null) {
                throw new ValidationException(label, List.of("body is required"));
            }
            if (bodyType != null) {
                try {
                    JsonNode spec = HttpTransport.MAPPER.readTree(bodyType);
                    Validator.check(spec, HttpTransport.MAPPER.valueToTree(body), label);
                } catch (JsonProcessingException error) {
                    throw new IllegalStateException("bad body type spec", error);
                }
            }
            Map<String, Object> query = new LinkedHashMap<>();
            Map<String, Object> rest = new LinkedHashMap<>();
            given.forEach((key, value) -> (queryFields.contains(key) ? query : rest).put(key, value));
            Object payload = body;
            boolean sends = hasBody;
            if (!sends && (emptyBody || !rest.isEmpty())) {
                payload = bodyWrapper != null ? Map.of(bodyWrapper, rest) : rest;
                sends = true;
            }
            return new Request(method, path, query, payload, sends, idempotent, retry, timeout);
        }
    }
}
