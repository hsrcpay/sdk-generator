// End-to-end test of the generated Java SDK (../out) against the shared mock server (../mock/server.py).
// tests/e2e/run.sh starts the server and sets ACME_MOCK_URL; the build sets ACME_API_KEY=sk_test_env.
package com.acme.e2e;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTimeoutPreemptively;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.acme.AcmeClient;
import com.acme.ApiException;
import com.acme.ConflictException;
import com.acme.ConnectionException;
import com.acme.ErrorCode;
import com.acme.ErrorKind;
import com.acme.InternalServerException;
import com.acme.KeyKind;
import com.acme.NotFoundException;
import com.acme.OutcomeUnknownException;
import com.acme.Page;
import com.acme.RateLimitException;
import com.acme.RequestOptions;
import com.acme.ResponseInfo;
import com.acme.TimeoutException;
import com.acme.ValidationException;
import com.acme.Webhook;
import com.acme.WebhookSignatureException;
import com.acme.models.Charge;
import com.acme.models.ChargeStatus;
import com.acme.models.CreateCardLookupParams;
import com.acme.models.CreateCardLookupParamsExpiry;
import com.acme.models.CreateChargeParams;
import com.acme.models.CreatePaymentMethodParamsCard;
import com.acme.models.Currency;
import com.acme.models.ListChargesParams;
import com.acme.models.PaymentMethod;
import com.acme.models.Refund;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.atomic.AtomicReference;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.function.Executable;

class E2ETest {
    private static final String MOCK = System.getenv().getOrDefault("ACME_MOCK_URL", "http://127.0.0.1:4010");
    private static final ObjectMapper JSON = new ObjectMapper();
    private static final HttpClient CONTROL = HttpClient.newHttpClient();
    private static final String EVENT = "{\"id\":\"evt_1\",\"type\":\"charge.succeeded\",\"data\":{\"id\":\"ch_1\"}}";

    private static JsonNode call(String method, String path, Object body) throws Exception {
        HttpRequest request = HttpRequest.newBuilder(URI.create(MOCK + path))
                .header("Content-Type", "application/json")
                .method(method, body == null ? HttpRequest.BodyPublishers.noBody()
                        : HttpRequest.BodyPublishers.ofString(JSON.writeValueAsString(body)))
                .build();
        String text = CONTROL.send(request, HttpResponse.BodyHandlers.ofString()).body();
        return text.isEmpty() ? null : JSON.readTree(text);
    }

    private static Map<String, Object> reply(int status, Object body, Map<String, String> headers) {
        java.util.HashMap<String, Object> reply = new java.util.HashMap<>();
        reply.put("status", status);
        reply.put("body", body);
        reply.put("headers", headers);
        return reply;
    }

    private static Map<String, Object> reply(int status, Object body) {
        return reply(status, body, Map.of());
    }

    private static Map<String, Object> drop() {
        return Map.of("status", 200, "drop", true, "headers", Map.of());
    }

    private static Map<String, Object> ok(Object data) {
        return reply(200, Map.of("data", data));
    }

    private static Map<String, Object> keyInUse() {
        return reply(409, Map.of("error",
                Map.of("type", "conflict", "code", "idempotency_key_in_use", "message", "still running")));
    }

    private static Map<String, Object> charge(String id) {
        return Map.of("id", id, "amount", 100, "currency", "USD", "status", "succeeded", "created_at", "2026-12-19T00:00:00Z");
    }

    @SafeVarargs
    private static void queue(Map<String, Object>... replies) throws Exception {
        call("POST", "/__mock/replies", List.of(replies));
    }

    private static List<JsonNode> seen() throws Exception {
        List<JsonNode> out = new ArrayList<>();
        call("GET", "/__mock/seen", null).forEach(out::add);
        return out;
    }

    private static List<String> query(JsonNode request, String name) {
        List<String> out = new ArrayList<>();
        for (JsonNode pair : request.get("query")) {
            if (pair.get(0).asText().equals(name)) {
                out.add(pair.get(1).asText());
            }
        }
        return out;
    }

    private static AcmeClient client() {
        return AcmeClient.builder().apiKey("sk_test_123").baseUrl(MOCK).retryDelay(Duration.ofMillis(1)).build();
    }

    @BeforeEach
    void reset() throws Exception {
        call("POST", "/__mock/reset", Map.of());
    }

    @Test
    void readsTheKeyFromTheEnvironment() throws Exception {
        AcmeClient client = AcmeClient.builder().baseUrl(MOCK).build();
        assertTrue(client.isTestMode());
        queue(ok(charge("ch_1")));
        client.charges().retrieve("ch_1");
        assertEquals("Bearer sk_test_env", seen().get(0).get("headers").get("authorization").asText());
    }

    @Test
    void refusesTheWrongKindOfKey() {
        ValidationException error = assertThrows(ValidationException.class, () -> AcmeClient.builder().apiKey("pk_test_123").build());
        assertTrue(error.getMessage().contains("secret key"), error.getMessage());
        assertEquals(KeyKind.PUBLISHABLE, KeyKind.detect("pk_live_1"));
    }

    @Test
    void sendsAuthVersionAndUserAgentAndEncodesPathParams() throws Exception {
        queue(ok(Map.of("id", "re_1", "amount", 5)));
        Refund refund = client().charges().refunds().retrieve("ch 1/x", "re_1");
        assertEquals(5L, refund.amount());
        JsonNode request = seen().get(0);
        assertEquals("/v1/charges/ch%201%2Fx/refunds/re_1", request.get("path").asText());
        JsonNode headers = request.get("headers");
        assertEquals("Bearer sk_test_123", headers.get("authorization").asText());
        assertEquals("2026-12-19", headers.get("acme-version").asText());
        assertTrue(headers.get("user-agent").asText().startsWith("acme-java/"));
    }

    @Test
    void splitsQueryAndBodyFieldsAndSendsExplicitNulls() throws Exception {
        queue(ok(charge("ch_1")));
        Charge charge = client().charges().create(CreateChargeParams.builder()
                .accountId("acct_1").amount(100).currency(Currency.USD).description(null).build());
        assertEquals("ch_1", charge.id());
        assertEquals(ChargeStatus.SUCCEEDED, charge.status());
        JsonNode request = seen().get(0);
        assertEquals(List.of("acct_1"), query(request, "account_id"));
        assertEquals("{\"amount\":100,\"currency\":\"USD\",\"description\":null}", request.get("body").toString());
    }

    @Test
    void sendsAnEmptyObjectWhenNoBodyFieldIsGiven() throws Exception {
        queue(ok(Map.of("id", "re_1", "amount", 5)));
        client().charges().refunds().create("ch_1");
        assertEquals("{}", seen().get(0).get("body").toString());
    }

    @Test
    void accessTokenClientSendsTheToken() throws Exception {
        queue(ok(charge("ch_1")));
        AcmeClient.withAccessToken(" eyJhbGciOi.e30.c2ln ").baseUrl(MOCK).build().charges().retrieve("ch_1");
        assertEquals("Bearer eyJhbGciOi.e30.c2ln", seen().get(0).get("headers").get("authorization").asText());
        Map.of("", "accessToken is required", "sk_test_123", "accessToken is an API key").forEach((token, message) -> {
            ValidationException error =
                    assertThrows(ValidationException.class, () -> AcmeClient.withAccessToken(token).build());
            assertTrue(error.getMessage().contains(message), error.getMessage());
        });
    }

    @Test
    void repeatsArrayQueryParamsAndSendsFalseFlags() throws Exception {
        Map<String, Object> page = reply(200, Map.of("data", List.of(), "total", 0, "page", 1, "limit", 10, "pages", 0));
        queue(page, page);
        AcmeClient client = client();
        client.charges().list(ListChargesParams.builder()
                .status(List.of(ChargeStatus.SUCCEEDED, ChargeStatus.FAILED)).includeDeleted(false).build());
        client.charges().list(ListChargesParams.builder().limit(10).includeDeleted(true).build());
        List<JsonNode> requests = seen();
        assertEquals(List.of("succeeded", "failed"), query(requests.get(0), "status"));
        assertEquals(List.of("false"), query(requests.get(0), "include_deleted"));
        assertEquals(List.of(), query(requests.get(0), "limit"));
        assertEquals(List.of("true"), query(requests.get(1), "include_deleted"));
        assertEquals(List.of("10"), query(requests.get(1), "limit"));
    }

    @Test
    void validatesArgumentsBeforeSending() throws Exception {
        AcmeClient client = client();
        Map<String, Executable> calls = Map.of(
                "amount", () -> client.charges().create(CreateChargeParams.builder().amount(0).currency(Currency.USD).build()),
                "currency", () -> client.charges().create(CreateChargeParams.builder().amount(1).currency(Currency.of("XXX")).build()),
                "required", () -> client.charges().create(CreateChargeParams.builder().amount(1).build()),
                "chargeId", () -> client.charges().retrieve(""),
                "limit", () -> client.charges().list(ListChargesParams.builder().limit(101).build()));
        for (Map.Entry<String, Executable> entry : calls.entrySet()) {
            ValidationException error = assertThrows(ValidationException.class, entry.getValue(), entry.getKey());
            assertTrue(error.getMessage().contains(entry.getKey()), error.getMessage());
            assertEquals(ErrorKind.VALIDATION, ErrorKind.of(error));
        }
        assertEquals(List.of(), seen());
    }

    @Test
    void refusesTextThatBreaksAPatternWithoutShowingIt() throws Exception {
        AcmeClient client = client();
        String card = "4242424242424242";
        List<Map.Entry<String, Executable>> calls = List.of(
                Map.entry("bin", () -> client.cardLookups().create(CreateCardLookupParams.builder().bin(card).build())),
                Map.entry("bin", () -> client.cardLookups().create(CreateCardLookupParams.builder().bin("123456\n").build())),
                Map.entry("expiry.month", () -> client.cardLookups().create(CreateCardLookupParams.builder().bin("424242")
                        .expiry(CreateCardLookupParamsExpiry.builder().month(card).build()).build())),
                Map.entry("accepted shapes", () -> client.paymentMethods().create(CreatePaymentMethodParamsCard.builder().number(card + " x").build())));
        for (Map.Entry<String, Executable> entry : calls) {
            ValidationException error = assertThrows(ValidationException.class, entry.getValue(), entry.getKey());
            assertTrue(error.getMessage().contains(entry.getKey()), error.getMessage());
            assertFalse(error.toString().contains(card), error.toString());
        }
        assertEquals(List.of(), seen());

        queue(ok(Map.of("brand", "visa")));
        client.cardLookups().create(CreateCardLookupParams.builder().bin("42424242")
                .expiry(CreateCardLookupParamsExpiry.builder().month("12").build()).build());
        assertEquals("{\"bin\":\"42424242\",\"expiry\":{\"month\":\"12\"}}", seen().get(0).get("body").toString());
    }

    @Test
    void sendsAUnionBodyWithItsTag() throws Exception {
        queue(ok(Map.of("id", "pm_1", "type", "card")));
        PaymentMethod method = client().paymentMethods().create(CreatePaymentMethodParamsCard.builder().number("4242").build());
        assertEquals("pm_1", method.id());
        assertEquals("{\"type\":\"card\",\"number\":\"4242\"}", seen().get(0).get("body").toString());
    }

    @Test
    void createsOneIdempotencyKeyAndReusesItOnRetries() throws Exception {
        queue(reply(503, Map.of()), reply(502, Map.of()), ok(charge("ch_1")));
        client().charges().create(CreateChargeParams.builder().amount(1).currency(Currency.EUR).build());
        List<JsonNode> requests = seen();
        assertEquals(3, requests.size());
        Set<String> keys = new HashSet<>();
        requests.forEach(r -> keys.add(r.get("headers").get("idempotency-key").asText()));
        assertEquals(1, keys.size());
        assertTrue(keys.iterator().next().startsWith("acme_"));
    }

    @Test
    void sendsTheCallersIdempotencyKey() throws Exception {
        queue(ok(charge("ch_1")));
        client().charges().create(CreateChargeParams.builder().amount(1).currency(Currency.TRY).build(),
                RequestOptions.builder().idempotencyKey("order-42").build());
        assertEquals("order-42", seen().get(0).get("headers").get("idempotency-key").asText());
    }

    @Test
    void retriesAKeyThatIsStillInUseWithTheSameKey() throws Exception {
        queue(keyInUse(), ok(charge("ch_1")));
        client().charges().create(CreateChargeParams.builder().amount(1).currency(Currency.EUR).build());
        List<JsonNode> requests = seen();
        assertEquals(2, requests.size());
        assertEquals(requests.get(0).get("headers").get("idempotency-key"), requests.get(1).get("headers").get("idempotency-key"));
    }

    @Test
    void reportsAKeyThatStaysInUseAsAnUnknownOutcome() throws Exception {
        queue(keyInUse(), keyInUse(), keyInUse());
        OutcomeUnknownException error = assertThrows(OutcomeUnknownException.class,
                () -> client().charges().create(CreateChargeParams.builder().amount(1).currency(Currency.EUR).build()));
        List<JsonNode> requests = seen();
        assertEquals(3, requests.size());
        assertEquals(requests.get(0).get("headers").get("idempotency-key").asText(), error.idempotencyKey());
        assertEquals(409, ((ApiException) error.getCause()).status());
        assertEquals(ErrorKind.OUTCOME_UNKNOWN, ErrorKind.of(error));
        assertFalse(ErrorKind.isRetryable(error));
    }

    @Test
    void usesTheTimeoutOfTheEndpointUnlessTheClientSetsOne() throws Exception {
        Map<String, Object> slow = new java.util.HashMap<>(ok(charge("ch_1")));
        slow.put("delay", 1.5);
        queue(slow, slow);
        TimeoutException error = assertThrows(TimeoutException.class, () -> client().charges().capture("ch_1"));
        assertEquals(seen().get(0).get("headers").get("idempotency-key").asText(), error.idempotencyKey().orElseThrow());
        AcmeClient patient = AcmeClient.builder().apiKey("sk_test_123").baseUrl(MOCK).timeout(Duration.ofSeconds(10)).build();
        assertEquals("ch_1", patient.charges().capture("ch_1").id());
    }

    @Test
    void neverRetriesAnOperationMarkedNotRetryable() throws Exception {
        queue(reply(503, Map.of("error", Map.of("type", "api_error", "code", "unavailable", "message", "down"))), ok(charge("ch_1")));
        InternalServerException error = assertThrows(InternalServerException.class, () -> client().charges().capture("ch_1"));
        assertEquals(503, error.status());
        assertEquals(1, seen().size());
    }

    @Test
    void honorsRetryAfterAndMaxRetries() throws Exception {
        Map<String, Object> limited = reply(429, Map.of(), Map.of("retry-after", "0"));
        queue(limited, ok(charge("ch_1")), limited);
        AcmeClient client = client();
        client.charges().retrieve("ch_1");
        RateLimitException error = assertThrows(RateLimitException.class,
                () -> client.charges().retrieve("ch_1", RequestOptions.builder().maxRetries(0).build()));
        assertEquals(Duration.ZERO, error.retryAfter().orElseThrow());
        assertEquals(ErrorKind.RATE_LIMITED, ErrorKind.of(error));
        assertTrue(ErrorKind.isRetryable(error));
        assertEquals(3, seen().size());
    }

    @Test
    void retriesNetworkFailuresThenReportsThem() throws Exception {
        queue(drop(), ok(charge("ch_1")));
        assertEquals("ch_1", client().charges().retrieve("ch_1").id());
        // The JDK client repeats a dropped GET once on its own, so each attempt may take two drops.
        queue(drop(), drop(), drop(), drop());
        AcmeClient client = AcmeClient.builder().apiKey("sk_test_123").baseUrl(MOCK).maxRetries(1).retryDelay(Duration.ofMillis(1)).build();
        ConnectionException error = assertThrows(ConnectionException.class, () -> client.charges().retrieve("ch_1"));
        assertEquals(ErrorKind.NETWORK, ErrorKind.of(error));
        assertTrue(ErrorKind.isRetryable(error));
    }

    @Test
    void timesOutWhenTheBodyStalls() throws Exception {
        Map<String, Object> stall = Map.of("stall", true);
        AcmeClient client = AcmeClient.builder().apiKey("sk_test_123").baseUrl(MOCK).retryDelay(Duration.ofMillis(1))
                .timeout(Duration.ofMillis(300)).maxRetries(1).build();
        queue(stall, ok(charge("ch_1")));
        assertEquals("ch_1", assertTimeoutPreemptively(Duration.ofSeconds(5), () -> client.charges().retrieve("ch_1")).id());
        queue(stall, stall);
        TimeoutException error = assertThrows(TimeoutException.class,
                () -> assertTimeoutPreemptively(Duration.ofSeconds(5), () -> client.charges().retrieve("ch_1")));
        assertEquals(ErrorKind.TIMEOUT, ErrorKind.of(error));
        assertEquals(4, seen().size());
    }

    @Test
    void readsTypedErrorsFromTheErrorEnvelope() throws Exception {
        queue(reply(404, Map.of("error", Map.of("type", "invalid_request", "code", "resource_missing",
                "message", "No such charge", "param", "id", "request_id", "req_body"))));
        NotFoundException error = assertThrows(NotFoundException.class, () -> client().charges().retrieve("ch_x"));
        assertTrue(error instanceof ApiException);
        assertEquals(ErrorCode.RESOURCE_MISSING, error.errorCode().orElseThrow());
        assertEquals("invalid_request", error.type().orElseThrow());
        assertEquals("id", error.param().orElseThrow());
        assertEquals("req_body", error.requestId().orElseThrow());
        assertTrue(error.getMessage().startsWith("No such charge"));
        assertEquals(ErrorKind.NOT_FOUND, ErrorKind.of(error));
    }

    @Test
    void readsTheLegacyErrorEnvelope() throws Exception {
        queue(reply(409, Map.of("success", false, "message", "Conflict", "error",
                Map.of("code", 409, "message", "busy", "details", Map.of("code", "in_use", "field", "x")))));
        ConflictException error = assertThrows(ConflictException.class, () -> client().charges().retrieve("ch_1"));
        assertEquals("in_use", error.errorCode().orElseThrow());
        assertEquals("x", error.param().orElseThrow());
        assertEquals("req_1", error.requestId().orElseThrow());
    }

    private static Map<String, Object> page(int n, String... ids) {
        List<Object> data = new ArrayList<>();
        for (String id : ids) {
            data.add(charge(id));
        }
        return reply(200, Map.of("data", data, "total", 3, "page", n, "limit", 2, "pages", 2));
    }

    @Test
    void paginatesThroughEveryPage() throws Exception {
        queue(page(1, "a", "b"), page(2, "c"));
        List<String> ids = new ArrayList<>();
        for (Charge charge : client().charges().list(ListChargesParams.builder().limit(2).build())) {
            ids.add(charge.id());
        }
        assertEquals(List.of("a", "b", "c"), ids);
        List<JsonNode> requests = seen();
        assertEquals(2, requests.size());
        assertEquals(List.of("2"), query(requests.get(1), "page"));
        assertEquals(List.of("2"), query(requests.get(1), "limit"));
    }

    @Test
    void returnsOnePageWithItsCounters() throws Exception {
        queue(reply(200, Map.of("data", List.of(charge("a")), "total", 7, "page", 1, "limit", 1, "pages", 7)));
        Page<Charge> page = client().charges().list();
        assertEquals(1, page.data().size());
        assertEquals(7, page.total());
        assertEquals(7, page.pages());
        assertTrue(page.hasNextPage());
    }

    @Test
    void returnsTheHttpExchange() throws Exception {
        queue(ok(charge("ch_1")));
        AtomicReference<ResponseInfo> info = new AtomicReference<>();
        Charge charge = client().charges().retrieve("ch_1", RequestOptions.builder().onResponse(info::set).build());
        assertEquals("ch_1", charge.id());
        assertNotNull(info.get());
        assertEquals(200, info.get().statusCode());
        assertEquals("req_1", info.get().requestId());
        assertEquals("req_1", info.get().header("X-Request-Id").orElseThrow());
    }

    @Test
    void deletesWithAnEmptyResponse() throws Exception {
        queue(reply(204, null));
        client().charges().delete("ch_1");
        assertEquals("DELETE", seen().get(0).get("method").asText());
    }

    private static String sign(String secret, String payload) throws Exception {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(secret.getBytes(StandardCharsets.UTF_8), "HmacSHA256"));
        return HexFormat.of().formatHex(mac.doFinal(payload.getBytes(StandardCharsets.UTF_8)));
    }

    private static String timestamped(String secret, long t) throws Exception {
        return "t=" + t + ",v1=" + sign(secret, t + "." + EVENT);
    }

    private static long now() {
        return System.currentTimeMillis() / 1000;
    }

    @Test
    void webhooksAcceptATimestampedSignatureAndParseTheEvent() throws Exception {
        JsonNode event = Webhook.constructEvent(EVENT, timestamped("whsec_1", now()), "whsec_1");
        assertEquals("evt_1", event.get("id").asText());
        assertEquals("ch_1", event.get("data").get("id").asText());
    }

    @Test
    void webhooksReadHeadersAndAcceptAnySecretDuringRotation() throws Exception {
        String signature = Webhook.signature(Map.of("Acme-Signature", List.of(timestamped("whsec_new", now()))));
        Webhook.verifySignature(EVENT, signature, List.of("whsec_old", "whsec_new"));
        assertFalse(signature.isEmpty());
    }

    @Test
    void webhooksRejectStaleTamperedAndMissingSignatures() throws Exception {
        long now = now();
        Object[][] checks = {
            {EVENT, timestamped("whsec_1", now - 3600), "whsec_1", "tolerance"},
            {"{}", timestamped("whsec_1", now), "whsec_1", "does not match"},
            {EVENT, null, "whsec_1", "Missing"},
            {EVENT, timestamped("whsec_1", now), "wrong", "does not match"},
        };
        for (Object[] check : checks) {
            WebhookSignatureException error = assertThrows(WebhookSignatureException.class,
                    () -> Webhook.verifySignature((String) check[0], (String) check[1], (String) check[2]));
            assertTrue(error.getMessage().contains((String) check[3]), error.getMessage());
        }
    }

    @Test
    void webhooksAcceptTheLegacyHexSignature() throws Exception {
        Webhook.verifySignature(EVENT, "sha256=" + sign("whsec_1", EVENT), "whsec_1");
        assertTrue(true);
    }
}
