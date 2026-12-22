{{ header }}

package {{ package }};

import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/** Kinds of API keys, and the checks a client runs on its key. */
public final class KeyKind {
{% for k in keys %}
    public static final String {{ k.const }} = {{ k.name | tojson }};
{% endfor %}

    /** The environment variable the server-side clients read when no key is given. */
    public static final String API_KEY_ENV = {{ project.api_key_env | tojson }};

    /** The API recognises a key by its prefix appearing within its first {{ auth.prefix_window }} characters. */
    private static final int PREFIX_WINDOW = {{ auth.prefix_window }};

    private static final Map<String, List<String>> PREFIXES = new LinkedHashMap<>();
    private static final Map<String, String> EXAMPLES = new LinkedHashMap<>();
    private static final Map<String, String> CLIENT_FOR_KEY = new LinkedHashMap<>();
    private static final Set<String> BROWSER_SAFE = Set.of({% for name in browser_safe %}{% if not loop.first %}, {% endif %}{{ name | tojson }}{% endfor %});

    static {
{% for k in keys %}
        PREFIXES.put({{ k.name | tojson }}, List.of({% for p in k.prefixes %}{% if not loop.first %}, {% endif %}{{ p | tojson }}{% endfor %}));
        EXAMPLES.put({{ k.name | tojson }}, {{ k.example | tojson }});
{% if k.client %}
        CLIENT_FOR_KEY.put({{ k.name | tojson }}, {{ k.client | tojson }});
{% endif %}
{% endfor %}
    }

    private KeyKind() {
    }

    /** The kind of a key (a constant of this class), or null when no known prefix appears. */
    public static String detect(String apiKey) {
        String head = apiKey.length() > PREFIX_WINDOW ? apiKey.substring(0, PREFIX_WINDOW) : apiKey;
        for (Map.Entry<String, List<String>> entry : PREFIXES.entrySet()) {
            for (String prefix : entry.getValue()) {
                if (head.contains(prefix)) {
                    return entry.getKey();
                }
            }
        }
        return null;
    }
{% if auth.test_marker %}

    /** Sandbox keys carry {@code {{ auth.test_marker }}}; the API resolves the sandbox from the key itself. */
    public static boolean isTestKey(String apiKey) {
        return apiKey.contains({{ auth.test_marker | tojson }});
    }
{% endif %}

    /** The trimmed key, after checking that it is present and of the expected kind. */
    static String resolve(String apiKey, String expected, String client, String option, boolean fromEnv) {
        if (apiKey == null && fromEnv) {
            apiKey = System.getenv(API_KEY_ENV);
        }
        if (apiKey == null || apiKey.isBlank()) {
            String hint = fromEnv ? " (or set " + API_KEY_ENV + ")" : "";
            throw new ValidationException(client + " arguments", List.of(option + " is required" + hint));
        }
        String key = apiKey.strip();
        if (expected != null) {
            String kind = detect(key);
            if (!expected.equals(kind)) {
                throw new ValidationException(client + " arguments", List.of(mismatch(client, expected, kind)));
            }
        }
        return key;
    }

{% if access_tokens %}
    /** The trimmed OAuth access token, after checking that it is present and not an API key. */
    static String accessToken(String token, String client) {
        if (token.isBlank()) {
            throw new ValidationException(client + " arguments", List.of("accessToken is required"));
        }
        String value = token.strip();
        if (detect(value) != null) {
            throw new ValidationException(client + " arguments",
                    List.of("accessToken is an API key: pass it to the builder as the key"));
        }
        return value;
    }

{% endif %}
    private static String mismatch(String client, String expected, String actual) {
        String example = EXAMPLES.getOrDefault(expected, "");
        if (actual == null) {
            return client + " needs a " + expected + " API key (" + example + ")";
        }
        if (BROWSER_SAFE.contains(expected) && !BROWSER_SAFE.contains(actual)) {
            return client + " needs a " + expected + " key (" + example + "). Never use a " + actual
                    + " key in client-side code.";
        }
        String other = CLIENT_FOR_KEY.get(actual);
        return client + " needs a " + expected + " key (" + example + "). This is a " + actual + " key"
                + (other != null ? ": use " + other : "") + ".";
    }
}
