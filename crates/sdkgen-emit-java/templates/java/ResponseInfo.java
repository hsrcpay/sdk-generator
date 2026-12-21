{{ header }}

package {{ package }};

import com.fasterxml.jackson.databind.JsonNode;
import java.net.http.HttpHeaders;
import java.util.Optional;

/**
 * The HTTP exchange of a call, from {@link RequestOptions.Builder#onResponse}.
 *
 * @param statusCode the HTTP status
 * @param headers the response headers
 * @param requestId the {@code {{ http.request_id_header }}} of the request, or null
 * @param body the decoded body, or null when empty
 */
public record ResponseInfo(int statusCode, HttpHeaders headers, String requestId, JsonNode body) {
    /** The first value of a response header (case-insensitive). */
    public Optional<String> header(String name) {
        return headers.firstValue(name);
    }
}
