{{ header }}

package {{ package }};

import com.fasterxml.jackson.core.JsonProcessingException;
import com.fasterxml.jackson.databind.JsonNode;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/**
 * Webhook signature verification. Accepted formats, in order:
 *
 * <ul>
{% for s in webhooks.schemes %}
{% if s == "timestamped" %}
 *   <li>{@code t=<unix seconds>,v1=<hex>}: HMAC-SHA256 of {@code <t>.<body>}, at most {@code tolerance} seconds old;
 *       several {@code v1=} are allowed.
{% elif s == "hex" %}
 *   <li>{@code sha256=<hex>}: HMAC-SHA256 of the body.
{% endif %}
{% endfor %}
 * </ul>
 */
public final class Webhook {
    /** Headers that carry the signature of a delivery, in the order they are read. */
    public static final List<String> SIGNATURE_HEADERS = List.of({% for h in webhooks.headers %}{% if not loop.first %}, {% endif %}{{ h | tojson }}{% endfor %});

    /** Largest accepted age of a timestamped signature, in seconds. */
    public static final long DEFAULT_TOLERANCE = {{ webhooks.tolerance_seconds }};

    private Webhook() {
    }

    /** The signature header of a delivery from its headers (case-insensitive), or null. */
    public static String signature(Map<String, List<String>> headers) {
        for (String name : SIGNATURE_HEADERS) {
            for (Map.Entry<String, List<String>> entry : headers.entrySet()) {
                if (entry.getKey().equalsIgnoreCase(name) && !entry.getValue().isEmpty()
                        && !entry.getValue().get(0).isEmpty()) {
                    return entry.getValue().get(0);
                }
            }
        }
        return null;
    }

    /**
     * Checks the signature of a delivery. {@code payload} is the raw request body, exactly as received. Several
     * secrets are accepted while you rotate them.
     *
     * @throws WebhookSignatureException when the signature does not verify
     */
    public static void verifySignature(String payload, String signature, List<String> secrets) {
        verifySignature(payload, signature, secrets, DEFAULT_TOLERANCE, System.currentTimeMillis() / 1000);
    }

    /** {@link #verifySignature(String, String, List)} with one secret. */
    public static void verifySignature(String payload, String signature, String secret) {
        verifySignature(payload, signature, List.of(secret));
    }

    /** {@link #verifySignature(String, String, List)} with an explicit tolerance and clock, in seconds. */
    public static void verifySignature(String payload, String signature, List<String> secrets, long tolerance, long now) {
        if (signature == null || signature.isEmpty()) {
            throw new WebhookSignatureException("Missing webhook signature header");
        }
        if (secrets.isEmpty() || secrets.stream().anyMatch(s -> s == null || s.isEmpty())) {
            throw new WebhookSignatureException("A webhook signing secret is required");
        }
{% if "timestamped" in webhooks.schemes %}
        String timestamp = null;
        List<String> signatures = new ArrayList<>();
        for (String part : signature.split(",")) {
            String[] pair = part.strip().split("=", 2);
            if (pair[0].equals("t") && pair.length == 2 && timestamp == null) {
                timestamp = pair[1];
            } else if (pair[0].equals("v1")) {
                signatures.add(pair.length == 2 ? pair[1] : "");
            }
        }
        if (timestamp != null && !signatures.isEmpty()) {
            long t;
            try {
                t = Long.parseLong(timestamp);
            } catch (NumberFormatException error) {
                throw new WebhookSignatureException("Malformed webhook signature timestamp");
            }
            if (Math.abs(now - t) > tolerance) {
                throw new WebhookSignatureException("Webhook signature timestamp is outside the tolerance");
            }
            for (String secret : secrets) {
                byte[] expected = hmac(secret, timestamp + "." + payload).getBytes(StandardCharsets.US_ASCII);
                for (String candidate : signatures) {
                    if (MessageDigest.isEqual(expected, candidate.toLowerCase(Locale.ROOT).getBytes(StandardCharsets.US_ASCII))) {
                        return;
                    }
                }
            }
            throw new WebhookSignatureException("Webhook signature does not match the payload");
        }
{% endif %}
{% if "hex" in webhooks.schemes %}
        if (signature.startsWith("sha256=")) {
            for (String secret : secrets) {
                byte[] expected = ("sha256=" + hmac(secret, payload)).getBytes(StandardCharsets.US_ASCII);
                if (MessageDigest.isEqual(expected, signature.getBytes(StandardCharsets.US_ASCII))) {
                    return;
                }
            }
            throw new WebhookSignatureException("Webhook signature does not match the payload");
        }
{% endif %}
        throw new WebhookSignatureException("Unrecognized webhook signature format");
    }

    /**
     * Verifies the signature, then parses the body.
     *
     * @throws WebhookSignatureException when the signature does not verify
     * @throws {{ prefix }}Exception when the body is not a JSON object
     */
    public static JsonNode constructEvent(String payload, String signature, List<String> secrets) {
        verifySignature(payload, signature, secrets);
        JsonNode event;
        try {
            event = HttpTransport.MAPPER.readTree(payload);
        } catch (JsonProcessingException error) {
            throw new {{ prefix }}Exception("Webhook body is not valid JSON", error);
        }
        if (event == null || !event.isObject()) {
            throw new {{ prefix }}Exception("Webhook body is not a JSON object");
        }
        return event;
    }

    /** {@link #constructEvent(String, String, List)} with one secret. */
    public static JsonNode constructEvent(String payload, String signature, String secret) {
        return constructEvent(payload, signature, List.of(secret));
    }

    private static String hmac(String secret, String data) {
        try {
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(secret.getBytes(StandardCharsets.UTF_8), "HmacSHA256"));
            return HexFormat.of().formatHex(mac.doFinal(data.getBytes(StandardCharsets.UTF_8)));
        } catch (GeneralSecurityException error) {
            throw new IllegalStateException("HmacSHA256 is not available", error);
        }
    }
}
