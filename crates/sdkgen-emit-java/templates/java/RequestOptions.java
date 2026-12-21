{{ header }}

package {{ package }};

import java.time.Duration;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.function.Consumer;

/** Per-call settings. Unset values fall back to the client's. */
public final class RequestOptions {
    final Duration timeout;
    final Integer maxRetries;
    final Map<String, String> headers;
    final String idempotencyKey;
    final Consumer<ResponseInfo> onResponse;

    private RequestOptions(Builder builder) {
        this.timeout = builder.timeout;
        this.maxRetries = builder.maxRetries;
        this.headers = Map.copyOf(builder.headers);
        this.idempotencyKey = builder.idempotencyKey;
        this.onResponse = builder.onResponse;
    }

    static final RequestOptions NONE = builder().build();

    public static Builder builder() {
        return new Builder();
    }

    /** Builds {@link RequestOptions}. */
    public static final class Builder {
        private Duration timeout;
        private Integer maxRetries;
        private final Map<String, String> headers = new LinkedHashMap<>();
        private String idempotencyKey;
        private Consumer<ResponseInfo> onResponse;

        private Builder() {
        }

        /** Timeout of each attempt. */
        public Builder timeout(Duration timeout) {
            this.timeout = timeout;
            return this;
        }

        /** How many times a failed call is repeated when that is safe. {@code 0} turns retries off. */
        public Builder maxRetries(int maxRetries) {
            this.maxRetries = maxRetries;
            return this;
        }

        /** An extra header, sent after the defaults. */
        public Builder header(String name, String value) {
            this.headers.put(name, value);
            return this;
        }

        /** The idempotency key to send instead of a generated one. */
        public Builder idempotencyKey(String idempotencyKey) {
            this.idempotencyKey = idempotencyKey;
            return this;
        }

        /** Receives the HTTP exchange (status, headers, request id) of the final attempt. */
        public Builder onResponse(Consumer<ResponseInfo> onResponse) {
            this.onResponse = onResponse;
            return this;
        }

        public RequestOptions build() {
            return new RequestOptions(this);
        }
    }
}
