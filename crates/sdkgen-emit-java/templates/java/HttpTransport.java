{{ header }}

package {{ package }};

import com.fasterxml.jackson.core.JsonProcessingException;
import com.fasterxml.jackson.databind.DeserializationFeature;
import com.fasterxml.jackson.databind.JavaType;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.json.JsonMapper;
import java.io.IOException;
import java.net.URI;
import java.net.URLEncoder;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.net.http.HttpTimeoutException;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.time.Duration;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import java.time.format.DateTimeParseException;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.TimeUnit;

/** Sends requests: headers, retries with backoff, idempotency keys and error decoding. */
final class HttpTransport {
    static final String VERSION = {{ version | tojson }}; // x-release-please-version
    static final String DEFAULT_BASE_URL = {{ project.base_url | tojson }};
{% if api_version.header %}
    static final String API_VERSION = {{ api_version.value | tojson }};
{% endif %}
    static final Duration DEFAULT_TIMEOUT = Duration.ofMillis({{ http.timeout_ms }});
    static final int DEFAULT_MAX_RETRIES = {{ http.max_retries }};
    static final Duration DEFAULT_RETRY_DELAY = Duration.ofMillis({{ http.retry_delay_ms }});
    private static final Duration MAX_BACKOFF = Duration.ofMillis({{ http.max_backoff_ms }});
    private static final String USER_AGENT = {{ (user_agent ~ "/") | tojson }} + VERSION;
    private static final Set<Integer> RETRYABLE_STATUS = Set.of({% for s in http.retry_statuses %}{% if not loop.first %}, {% endif %}{{ s }}{% endfor %});
    /** {@code error.code} of the 409 that says a request with the same idempotency key is still running. */
    private static final String KEY_IN_USE = {{ idempotency.in_use_code | tojson }};
    /** Methods that are safe to send twice. */
    private static final Set<String> SAFE_TO_REPEAT = Set.of("GET", "HEAD", "OPTIONS", "PUT", "DELETE");
{% if idempotency.auto %}
    /** Methods that get an idempotency key when the operation accepts one. */
    private static final Set<String> AUTO_IDEMPOTENT = Set.of({% for m in idempotency.methods %}{% if not loop.first %}, {% endif %}{{ m | tojson }}{% endfor %});
{% endif %}
    private static final SecureRandom RANDOM = new SecureRandom();

    static final ObjectMapper MAPPER = JsonMapper.builder()
            .disable(DeserializationFeature.FAIL_ON_UNKNOWN_PROPERTIES)
            .build();

    /** Client settings, from the client builder. */
    record Settings(String baseUrl, Duration timeout, int maxRetries, Duration retryDelay, String apiVersion,
            Map<String, String> headers, HttpClient httpClient) {
    }

    final String apiKey;
    private final String baseUrl;
    private final Duration timeout;
    private final int maxRetries;
    private final Duration retryDelay;
    private final String apiVersion;
    private final Map<String, String> headers;
    private final HttpClient client;

    HttpTransport(String apiKey, Settings settings) {
        List<String> issues = new ArrayList<>();
        Duration timeout = settings.timeout();
        if (timeout != null && (timeout.isNegative() || timeout.isZero())) {
            issues.add("timeout must be greater than zero");
        }
        if (settings.maxRetries() < 0) {
            issues.add("maxRetries must be a non-negative integer");
        }
        if (!issues.isEmpty()) {
            throw new ValidationException("client options", issues);
        }
        String base = settings.baseUrl() != null ? settings.baseUrl() : DEFAULT_BASE_URL;
        this.apiKey = apiKey;
        this.baseUrl = base.endsWith("/") ? base.substring(0, base.length() - 1) : base;
        this.timeout = timeout;
        this.maxRetries = settings.maxRetries();
        this.retryDelay = settings.retryDelay() != null ? settings.retryDelay() : DEFAULT_RETRY_DELAY;
{% if api_version.header %}
        this.apiVersion = settings.apiVersion() != null ? settings.apiVersion() : API_VERSION;
{% else %}
        this.apiVersion = null;
{% endif %}
        this.headers = Map.copyOf(settings.headers());
        this.client = settings.httpClient() != null ? settings.httpClient() : HttpClient.newBuilder()
                .connectTimeout(timeout != null ? timeout : DEFAULT_TIMEOUT)
                .followRedirects(HttpClient.Redirect.NEVER)
                .build();
    }

    /** A new idempotency key: {@code {{ idempotency.key_prefix }}} + a random UUID. */
    static String newIdempotencyKey() {
        byte[] bytes = new byte[16];
        RANDOM.nextBytes(bytes);
        bytes[6] = (byte) ((bytes[6] & 0x0f) | 0x40);
        bytes[8] = (byte) ((bytes[8] & 0x3f) | 0x80);
        long high = 0;
        long low = 0;
        for (int i = 0; i < 8; i++) {
            high = (high << 8) | (bytes[i] & 0xff);
            low = (low << 8) | (bytes[i + 8] & 0xff);
        }
        return {{ idempotency.key_prefix | tojson }} + new UUID(high, low);
    }

    static JavaType type(Class<?> type) {
        return MAPPER.getTypeFactory().constructType(type);
    }

    static JavaType list(JavaType item) {
        return MAPPER.getTypeFactory().constructCollectionType(List.class, item);
    }

    static JavaType map(JavaType value) {
        return MAPPER.getTypeFactory().constructMapType(Map.class, type(String.class), value);
    }

    /** The {@code {{ data_field }}} of the answer, decoded as {@code type}. */
    <T> T data(Request request, RequestOptions options, JavaType type) {
        JsonNode body = send(request, options).body();
{% if data_field %}
        JsonNode data = body == null ? null : body.get({{ data_field | tojson }});
{% else %}
        JsonNode data = body;
{% endif %}
        return decode(data, type);
    }

    /** The whole answer. */
    JsonNode raw(Request request, RequestOptions options) {
        return send(request, options).body();
    }

    void none(Request request, RequestOptions options) {
        send(request, options);
    }

    <T> Page<T> page(Request request, RequestOptions options, JavaType item) {
        JsonNode body = send(request, options).body();
        return new Page<>(body, this, request, options, item);
    }

    <T> T decode(JsonNode node, JavaType type) {
        if (node == null || node.isNull()) {
            return null;
        }
        try {
            return MAPPER.treeToValue(node, type);
        } catch (JsonProcessingException | IllegalArgumentException error) {
            throw new {{ prefix }}Exception("Response does not match the expected type " + type, error);
        }
    }

    ResponseInfo send(Request request, RequestOptions options) {
        RequestOptions opts = options != null ? options : RequestOptions.NONE;
        String key = idempotencyKey(request, opts);
        int retries = retries(request, key, opts);
        Duration attemptTimeout = attemptTimeout(request, opts);
        HttpRequest http = build(request, key, opts, attemptTimeout);
        for (int attempt = 0;; attempt++) {
            HttpResponse<String> response;
            try {
                response = exchange(http, attemptTimeout);
            } catch (HttpTimeoutException error) {
                if (attempt >= retries) {
                    throw new TimeoutException("Request timed out after " + attemptTimeout, error, key);
                }
                sleep(backoff(attempt, null));
                continue;
            } catch (IOException error) {
                if (attempt >= retries) {
                    throw new ConnectionException(error.getMessage() != null ? error.getMessage() : error.toString(), error, key);
                }
                sleep(backoff(attempt, null));
                continue;
            } catch (InterruptedException error) {
                Thread.currentThread().interrupt();
                throw new ConnectionException("Interrupted", error);
            }
            ResponseInfo info = parse(response);
            ApiException failure = failure(response, info);
            boolean keyInUse = key != null && failure != null && failure.status() == 409
                    && failure.errorCode().filter(KEY_IN_USE::equals).isPresent();
            Duration wait = shouldRetry(response, attempt, retries, keyInUse);
            if (wait == null) {
                if (opts.onResponse != null) {
                    opts.onResponse.accept(info);
                }
                if (keyInUse) {
                    throw new OutcomeUnknownException(key, failure);
                }
                if (failure != null) {
                    throw failure;
                }
                return info;
            }
            sleep(wait);
        }
    }

    /** The exception of a non-2xx answer, or null. */
    private static ApiException failure(HttpResponse<String> response, ResponseInfo info) {
        if (info.statusCode() >= 200 && info.statusCode() < 300) {
            return null;
        }
        JsonNode body = info.body() != null ? info.body() : MAPPER.getNodeFactory().textNode(reason(info.statusCode()));
        return ApiException.of(info.statusCode(), body, info.requestId(), retryAfter(response), response.headers());
    }

    private Duration attemptTimeout(Request request, RequestOptions options) {
        if (options.timeout != null) {
            return options.timeout;
        }
        if (timeout != null) {
            return timeout;
        }
        return request.timeout != null ? request.timeout : DEFAULT_TIMEOUT;
    }

    /**
     * One attempt, headers and body within {@code attemptTimeout}. The timeout of an {@link HttpRequest} ends at the headers
     * on older JDKs, so a body that stalls would block the caller for good.
     */
    private HttpResponse<String> exchange(HttpRequest http, Duration attemptTimeout) throws IOException, InterruptedException {
        CompletableFuture<HttpResponse<String>> pending =
                client.sendAsync(http, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        try {
            return pending.get(attemptTimeout.toNanos(), TimeUnit.NANOSECONDS);
        } catch (java.util.concurrent.TimeoutException error) {
            pending.cancel(true);
            throw new HttpTimeoutException("no complete answer within " + attemptTimeout);
        } catch (InterruptedException error) {
            pending.cancel(true);
            throw error;
        } catch (ExecutionException error) {
            if (error.getCause() instanceof IOException cause) {
                throw cause;
            }
            throw new IOException(error.getCause());
        }
    }

    private String idempotencyKey(Request request, RequestOptions options) {
        if (options.idempotencyKey != null && !options.idempotencyKey.isEmpty()) {
            return options.idempotencyKey;
        }
{% if idempotency.auto %}
        if (request.idempotent && AUTO_IDEMPOTENT.contains(request.method)) {
            return newIdempotencyKey();
        }
{% endif %}
        return null;
    }

    private int retries(Request request, String key, RequestOptions options) {
        if (!request.retry) {
            return 0;
        }
        if (!SAFE_TO_REPEAT.contains(request.method) && !(request.idempotent && key != null)) {
            return 0;
        }
        return options.maxRetries != null ? options.maxRetries : maxRetries;
    }

    private Duration backoff(int attempt, Duration retryAfter) {
        if (retryAfter != null) {
            return retryAfter;
        }
        long base = retryDelay.toNanos();
        long delay = base * (1L << Math.min(attempt, 30)) + (long) (ThreadLocalRandom.current().nextDouble() * base);
        return Duration.ofNanos(Math.min(delay, MAX_BACKOFF.toNanos()));
    }

    /** The wait before the next attempt, or null when the response is final. */
    private Duration shouldRetry(HttpResponse<String> response, int attempt, int retries, boolean keyInUse) {
        if (!(keyInUse || RETRYABLE_STATUS.contains(response.statusCode())) || attempt >= retries) {
            return null;
        }
        Duration retryAfter = retryAfter(response);
        // A wait longer than the backoff cap (planned maintenance) is reported instead of slept through.
        if (retryAfter != null && retryAfter.compareTo(MAX_BACKOFF) > 0) {
            return null;
        }
        return backoff(attempt, retryAfter);
    }

    private static void sleep(Duration duration) {
        try {
            Thread.sleep(duration.toMillis(), (int) (duration.toNanos() % 1_000_000));
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            throw new ConnectionException("Interrupted", error);
        }
    }

    private HttpRequest build(Request request, String key, RequestOptions options, Duration attemptTimeout) {
        String query = encodeQuery(request.query);
        URI uri = URI.create(baseUrl + request.path + (query.isEmpty() ? "" : "?" + query));
        Map<String, String> all = new LinkedHashMap<>(headers);
        // An empty key sends no credential: endpoints that authenticate the call by its body.
        if (!apiKey.isEmpty()) {
            all.put({{ auth.header | tojson }}, {{ auth_prefix | tojson }} + apiKey);
        }
        all.put("Accept", "application/json");
        all.put("User-Agent", USER_AGENT);
{% if api_version.header %}
        all.put({{ api_version.header | tojson }}, apiVersion);
{% endif %}
        all.putAll(options.headers);
        HttpRequest.BodyPublisher publisher = HttpRequest.BodyPublishers.noBody();
        if (request.hasBody) {
            all.put("Content-Type", "application/json");
            try {
                publisher = HttpRequest.BodyPublishers.ofString(MAPPER.writeValueAsString(request.body), StandardCharsets.UTF_8);
            } catch (JsonProcessingException error) {
                throw new ValidationException("request body", List.of(error.getOriginalMessage()));
            }
        }
        if (key != null) {
            all.put({{ http.idempotency_header | tojson }}, key);
        }
        HttpRequest.Builder builder = HttpRequest.newBuilder(uri).timeout(attemptTimeout).method(request.method, publisher);
        all.forEach(builder::header);
        return builder.build();
    }

    /** Only null is left out: false is a filter of its own. Collections repeat the parameter. */
    private static String encodeQuery(Map<String, Object> query) {
        List<String> pairs = new ArrayList<>();
        query.forEach((key, value) -> {
            Collection<?> values = value instanceof Collection<?> c ? c : java.util.Collections.singletonList(value);
            for (Object entry : values) {
                String text = queryValue(entry);
                if (text != null) {
                    pairs.add(encode(key) + "=" + encode(text));
                }
            }
        });
        return String.join("&", pairs);
    }

    private static String queryValue(Object value) {
        if (value == null) {
            return null;
        }
        // 5.0 is sent as 5: the API reads page and limit as whole numbers.
        if (value instanceof Double number && number == Math.rint(number) && Math.abs(number) < 1e15) {
            return Long.toString(number.longValue());
        }
        if (value instanceof Boolean || value instanceof Number || value instanceof String) {
            return value.toString();
        }
        JsonNode node = MAPPER.valueToTree(value);
        return node.isValueNode() ? node.asText() : node.toString();
    }

    private static String encode(String text) {
        return URLEncoder.encode(text, StandardCharsets.UTF_8).replace("+", "%20");
    }

    /** {@code Retry-After} (delta-seconds or HTTP date). */
    private static Duration retryAfter(HttpResponse<?> response) {
        String raw = response.headers().firstValue("Retry-After").map(String::strip).orElse("");
        if (raw.isEmpty()) {
            return null;
        }
        try {
            double seconds = Double.parseDouble(raw);
            return seconds >= 0 ? Duration.ofMillis(Math.round(seconds * 1000)) : null;
        } catch (NumberFormatException ignored) {
            // An HTTP date.
        }
        try {
            ZonedDateTime date = ZonedDateTime.parse(raw, DateTimeFormatter.RFC_1123_DATE_TIME);
            Duration wait = Duration.between(ZonedDateTime.now(date.getZone()), date);
            return wait.isNegative() ? Duration.ZERO : wait;
        } catch (DateTimeParseException ignored) {
            return null;
        }
    }

    private static String reason(int status) {
        return "Request failed with status " + status;
    }

    private static ResponseInfo parse(HttpResponse<String> response) {
        int status = response.statusCode();
        String requestId = response.headers().firstValue({{ http.request_id_header | tojson }}).orElse(null);
        String text = response.body();
        boolean success = status >= 200 && status < 300;
        JsonNode body = null;
        if (text != null && !text.isEmpty()) {
            try {
                body = MAPPER.readTree(text);
            } catch (JsonProcessingException error) {
                if (success) {
                    throw new ConnectionException("Response body is not valid JSON", error);
                }
                body = MAPPER.getNodeFactory().textNode(text.length() > 200 ? text.substring(0, 200) : text);
            }
        }
        return new ResponseInfo(status, response.headers(), requestId, body);
    }
}
