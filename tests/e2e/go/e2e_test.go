// End-to-end test of the generated Go SDK (./out) against the shared mock server (../mock/server.py).
//
// tests/e2e/run.sh starts the server and sets ACME_MOCK_URL.
package e2e

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"example.com/acme"
)

var mock = func() string {
	if url := os.Getenv("ACME_MOCK_URL"); url != "" {
		return url
	}
	return "http://127.0.0.1:4010"
}()

type reply map[string]any

func status(code int, body any, headers ...string) reply {
	h := map[string]string{}
	for i := 0; i+1 < len(headers); i += 2 {
		h[headers[i]] = headers[i+1]
	}
	return reply{"status": code, "body": body, "headers": h}
}

func ok(data any) reply { return status(200, map[string]any{"data": data}) }

func drop() reply { return reply{"status": 200, "drop": true} }

func keyInUse() reply {
	return status(409, map[string]any{"error": map[string]any{"type": "conflict", "code": "idempotency_key_in_use", "message": "still running"}})
}

func charge(id string) map[string]any {
	return map[string]any{"id": id, "amount": 100, "currency": "USD", "status": "succeeded", "created_at": "2026-12-19T00:00:00Z"}
}

type seenRequest struct {
	Method  string            `json:"method"`
	Path    string            `json:"path"`
	Query   [][2]string       `json:"query"`
	Headers map[string]string `json:"headers"`
	Body    any               `json:"body"`
}

func (r seenRequest) query(name string) []string {
	out := []string{}
	for _, kv := range r.Query {
		if kv[0] == name {
			out = append(out, kv[1])
		}
	}
	return out
}

func post(t *testing.T, path string, body any) {
	t.Helper()
	data, _ := json.Marshal(body)
	res, err := http.Post(mock+path, "application/json", bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
}

func reset(t *testing.T) { post(t, "/__mock/reset", map[string]any{}) }

func queue(t *testing.T, replies ...reply) { post(t, "/__mock/replies", replies) }

func seen(t *testing.T) []seenRequest {
	t.Helper()
	res, err := http.Get(mock + "/__mock/seen")
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	var out []seenRequest
	if err := json.NewDecoder(res.Body).Decode(&out); err != nil {
		t.Fatal(err)
	}
	return out
}

func client(t *testing.T, opts ...acme.Option) *acme.Client {
	t.Helper()
	reset(t)
	opts = append([]acme.Option{acme.WithBaseURL(mock), acme.WithRetryDelay(time.Millisecond)}, opts...)
	c, err := acme.NewClient("sk_test_123", opts...)
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func equal[T comparable](t *testing.T, got, want T) {
	t.Helper()
	if got != want {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func equalSlices(t *testing.T, got, want []string) {
	t.Helper()
	if !slices.Equal(got, want) {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func expectValidation(t *testing.T, err error, field string) {
	t.Helper()
	var v *acme.ValidationError
	if !errors.As(err, &v) || !strings.Contains(err.Error(), field) {
		t.Fatalf("want a ValidationError about %s, got %v", field, err)
	}
}

var ctx = context.Background()

func TestReadsTheKeyFromTheEnvironment(t *testing.T) {
	reset(t)
	t.Setenv("ACME_API_KEY", "sk_test_env")
	c, err := acme.NewClientFromEnv(acme.WithBaseURL(mock))
	if err != nil {
		t.Fatal(err)
	}
	equal(t, c.IsTestMode(), true)
	queue(t, ok(charge("ch_1")))
	if _, err := c.Charges.Retrieve(ctx, "ch_1"); err != nil {
		t.Fatal(err)
	}
	equal(t, seen(t)[0].Headers["authorization"], "Bearer sk_test_env")
}

func TestRefusesTheWrongKindOfKey(t *testing.T) {
	_, err := acme.NewClient("pk_test_123")
	expectValidation(t, err, "secret key")
	equal(t, acme.DetectKeyKind("pk_live_1"), acme.KeyKindPublishable)
}

func TestSendsAuthVersionAndUserAgentAndEncodesPathParams(t *testing.T) {
	c := client(t)
	queue(t, ok(map[string]any{"id": "re_1", "amount": 5}))
	refund, err := c.Charges.Refunds.Retrieve(ctx, "ch 1/x", "re_1")
	if err != nil {
		t.Fatal(err)
	}
	equal(t, refund.Amount, int64(5))
	r := seen(t)[0]
	equal(t, r.Path, "/v1/charges/ch%201%2Fx/refunds/re_1")
	equal(t, r.Headers["authorization"], "Bearer sk_test_123")
	equal(t, r.Headers["acme-version"], "2026-12-19")
	if !strings.HasPrefix(r.Headers["user-agent"], "acme-go/") {
		t.Fatalf("user-agent %q", r.Headers["user-agent"])
	}
}

func TestSplitsQueryAndBodyFieldsAndSendsExplicitNulls(t *testing.T) {
	c := client(t)
	queue(t, ok(charge("ch_1")))
	created, err := c.Charges.Create(ctx, &acme.CreateChargeParams{
		AccountID:   acme.Ptr("acct_1"),
		Amount:      100,
		Currency:    acme.CurrencyUsd,
		Description: acme.Null[string](),
	})
	if err != nil {
		t.Fatal(err)
	}
	equal(t, created.ID, "ch_1")
	equal(t, created.Status, acme.ChargeStatusSucceeded)
	r := seen(t)[0]
	equalSlices(t, r.query("account_id"), []string{"acct_1"})
	body, _ := json.Marshal(r.Body)
	equal(t, string(body), `{"amount":100,"currency":"USD","description":null}`)
}

func TestRepeatsArrayQueryParamsAndSendsFalseFlags(t *testing.T) {
	c := client(t)
	page := status(200, map[string]any{"data": []any{}, "total": 0, "page": 1, "limit": 10, "pages": 0})
	queue(t, page, page)
	statuses := []acme.ChargeStatus{acme.ChargeStatusSucceeded, acme.ChargeStatusFailed}
	if _, err := c.Charges.List(ctx, &acme.ListChargesParams{Status: statuses, IncludeDeleted: acme.Ptr(false)}); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Charges.List(ctx, &acme.ListChargesParams{Limit: acme.Ptr(int64(10)), IncludeDeleted: acme.Ptr(true)}); err != nil {
		t.Fatal(err)
	}
	requests := seen(t)
	equalSlices(t, requests[0].query("status"), []string{"succeeded", "failed"})
	equalSlices(t, requests[0].query("include_deleted"), []string{"false"})
	equalSlices(t, requests[0].query("limit"), []string{})
	equalSlices(t, requests[1].query("include_deleted"), []string{"true"})
	equalSlices(t, requests[1].query("limit"), []string{"10"})
}

func TestValidatesArgumentsBeforeSending(t *testing.T) {
	c := client(t)
	_, err := c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 0, Currency: acme.CurrencyUsd})
	expectValidation(t, err, "amount")
	_, err = c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: "XXX"})
	expectValidation(t, err, "currency")
	_, err = c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: acme.CurrencyUsd, SplitWith: []string{}})
	expectValidation(t, err, "split_with")
	_, err = c.Charges.Create(ctx, nil)
	expectValidation(t, err, "params")
	_, err = c.Charges.Retrieve(ctx, "")
	expectValidation(t, err, "chargeID")
	_, err = c.Charges.List(ctx, &acme.ListChargesParams{Limit: acme.Ptr(int64(101))})
	expectValidation(t, err, "limit")
	equal(t, acme.KindOf(err), acme.ErrorKindValidation)
	equal(t, len(seen(t)), 0)
}

func TestRefusesTextThatBreaksAPatternWithoutShowingIt(t *testing.T) {
	c := client(t)
	card := "4242424242424242"
	refused := func(field string, err error) {
		t.Helper()
		expectValidation(t, err, field)
		if strings.Contains(fmt.Sprintf("%v %+v", err, err), card) {
			t.Fatalf("the error shows the value: %v", err)
		}
	}
	_, err := c.CardLookups.Create(ctx, &acme.CreateCardLookupParams{Bin: card})
	refused("bin", err)
	_, err = c.CardLookups.Create(ctx, &acme.CreateCardLookupParams{Bin: "123456\n"})
	refused("bin", err)
	_, err = c.CardLookups.Create(ctx, &acme.CreateCardLookupParams{Bin: "424242", Expiry: &acme.CreateCardLookupParamsExpiry{Month: card}})
	refused("expiry.month", err)
	_, err = c.PaymentMethods.Create(ctx, acme.CreatePaymentMethodParamsCard{Number: card + " x"})
	refused("number", err)
	_, err = c.PaymentMethods.Create(ctx, &acme.CreatePaymentMethodParamsCard{Number: card + " x"})
	refused("number", err)
	equal(t, len(seen(t)), 0)

	queue(t, ok(map[string]any{"brand": "visa"}))
	if _, err := c.CardLookups.Create(ctx, &acme.CreateCardLookupParams{Bin: "42424242", Expiry: &acme.CreateCardLookupParamsExpiry{Month: "12"}}); err != nil {
		t.Fatal(err)
	}
	body, _ := json.Marshal(seen(t)[0].Body)
	equal(t, string(body), `{"bin":"42424242","expiry":{"month":"12"}}`)
}

func TestSendsAUnionBodyWithItsTag(t *testing.T) {
	c := client(t)
	queue(t, ok(map[string]any{"id": "pm_1", "type": "card"}))
	method, err := c.PaymentMethods.Create(ctx, acme.CreatePaymentMethodParamsCard{Number: "4242"})
	if err != nil {
		t.Fatal(err)
	}
	equal(t, method.ID, "pm_1")
	body, _ := json.Marshal(seen(t)[0].Body)
	equal(t, string(body), `{"number":"4242","type":"card"}`)
}

func TestCreatesOneIdempotencyKeyAndReusesItOnRetries(t *testing.T) {
	c := client(t)
	queue(t, status(503, map[string]any{}), status(502, map[string]any{}), ok(charge("ch_1")))
	if _, err := c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: acme.CurrencyEur}); err != nil {
		t.Fatal(err)
	}
	requests := seen(t)
	equal(t, len(requests), 3)
	key := requests[0].Headers["idempotency-key"]
	if !strings.HasPrefix(key, "acme_") {
		t.Fatalf("key %q", key)
	}
	for _, r := range requests {
		equal(t, r.Headers["idempotency-key"], key)
	}
}

func TestSendsTheCallersIdempotencyKey(t *testing.T) {
	c := client(t)
	queue(t, ok(charge("ch_1")))
	if _, err := c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: acme.CurrencyTry}, acme.WithIdempotencyKey("order-42")); err != nil {
		t.Fatal(err)
	}
	equal(t, seen(t)[0].Headers["idempotency-key"], "order-42")
}

func TestRetriesAKeyThatIsStillInUseWithTheSameKey(t *testing.T) {
	c := client(t)
	queue(t, keyInUse(), ok(charge("ch_1")))
	if _, err := c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: acme.CurrencyEur}); err != nil {
		t.Fatal(err)
	}
	requests := seen(t)
	equal(t, len(requests), 2)
	equal(t, requests[1].Headers["idempotency-key"], requests[0].Headers["idempotency-key"])
}

func TestReportsAKeyThatStaysInUseAsAnUnknownOutcome(t *testing.T) {
	c := client(t)
	queue(t, keyInUse(), keyInUse(), keyInUse())
	_, err := c.Charges.Create(ctx, &acme.CreateChargeParams{Amount: 1, Currency: acme.CurrencyEur})
	var unknown *acme.OutcomeUnknownError
	if !errors.As(err, &unknown) || errors.Is(err, acme.ErrConflict) {
		t.Fatalf("want an OutcomeUnknownError, got %v", err)
	}
	requests := seen(t)
	equal(t, len(requests), 3)
	equal(t, unknown.IdempotencyKey, requests[0].Headers["idempotency-key"])
	equal(t, unknown.Response.StatusCode, 409)
	equal(t, acme.KindOf(err), acme.ErrorKindOutcomeUnknown)
	equal(t, acme.IsRetryable(err), false)
}

func TestUsesTheTimeoutOfTheEndpointUnlessTheClientSetsOne(t *testing.T) {
	slow := ok(charge("ch_1"))
	slow["delay"] = 1.5
	c := client(t)
	queue(t, slow)
	_, err := c.Charges.Capture(ctx, "ch_1")
	var timeout *acme.TimeoutError
	if !errors.As(err, &timeout) {
		t.Fatalf("want a TimeoutError, got %v", err)
	}
	equal(t, timeout.IdempotencyKey, seen(t)[0].Headers["idempotency-key"])
	equal(t, acme.KindOf(err), acme.ErrorKindTimeout)
	c = client(t, acme.WithTimeout(10*time.Second))
	queue(t, slow)
	if _, err := c.Charges.Capture(ctx, "ch_1"); err != nil {
		t.Fatal(err)
	}
}

func TestNeverRetriesAnOperationMarkedNotRetryable(t *testing.T) {
	c := client(t)
	queue(t, status(503, map[string]any{"error": map[string]any{"type": "api_error", "code": "unavailable", "message": "down"}}), ok(charge("ch_1")))
	_, err := c.Charges.Capture(ctx, "ch_1")
	if !errors.Is(err, acme.ErrInternalServer) {
		t.Fatalf("want ErrInternalServer, got %v", err)
	}
	equal(t, len(seen(t)), 1)
}

func TestHonorsRetryAfterAndMaxRetries(t *testing.T) {
	c := client(t)
	limited := status(429, map[string]any{}, "retry-after", "0")
	queue(t, limited, ok(charge("ch_1")), limited)
	if _, err := c.Charges.Retrieve(ctx, "ch_1"); err != nil {
		t.Fatal(err)
	}
	_, err := c.Charges.Retrieve(ctx, "ch_1", acme.WithMaxRetries(0))
	var apiErr *acme.Error
	if !errors.As(err, &apiErr) || !errors.Is(err, acme.ErrRateLimit) {
		t.Fatalf("want a rate limit error, got %v", err)
	}
	if apiErr.RetryAfter == nil || *apiErr.RetryAfter != 0 {
		t.Fatalf("retry after %v", apiErr.RetryAfter)
	}
	equal(t, acme.KindOf(err), acme.ErrorKindRateLimited)
	equal(t, acme.IsRetryable(err), true)
	equal(t, len(seen(t)), 3)
}

func TestRetriesNetworkFailuresThenReportsThem(t *testing.T) {
	c := client(t)
	queue(t, drop(), ok(charge("ch_1")))
	got, err := c.Charges.Retrieve(ctx, "ch_1")
	if err != nil {
		t.Fatal(err)
	}
	equal(t, got.ID, "ch_1")
	queue(t, drop(), drop())
	_, err = c.Charges.Retrieve(ctx, "ch_1", acme.WithMaxRetries(1))
	var connection *acme.ConnectionError
	if !errors.As(err, &connection) {
		t.Fatalf("want a ConnectionError, got %v", err)
	}
	equal(t, acme.KindOf(err), acme.ErrorKindNetwork)
	equal(t, acme.IsRetryable(err), true)
}

func TestReadsTypedErrorsFromTheErrorEnvelope(t *testing.T) {
	c := client(t)
	body := map[string]any{"error": map[string]any{"type": "invalid_request", "code": "resource_missing", "message": "No such charge", "param": "id", "request_id": "req_body"}}
	queue(t, status(404, body))
	_, err := c.Charges.Retrieve(ctx, "ch_x")
	var apiErr *acme.Error
	if !errors.As(err, &apiErr) || !errors.Is(err, acme.ErrNotFound) {
		t.Fatalf("want a not found error, got %v", err)
	}
	equal(t, apiErr.Code, acme.ErrorCodeResourceMissing)
	equal(t, apiErr.Type, "invalid_request")
	equal(t, apiErr.Param, "id")
	equal(t, apiErr.RequestID, "req_body")
	equal(t, apiErr.Message, "No such charge")
	equal(t, acme.KindOf(err), acme.ErrorKindNotFound)
}

func TestReadsTheLegacyErrorEnvelope(t *testing.T) {
	c := client(t)
	queue(t, status(409, map[string]any{"success": false, "message": "Conflict", "error": map[string]any{"code": 409, "message": "busy", "details": map[string]any{"code": "in_use", "field": "x"}}}))
	_, err := c.Charges.Retrieve(ctx, "ch_1")
	var apiErr *acme.Error
	if !errors.As(err, &apiErr) || !errors.Is(err, acme.ErrConflict) {
		t.Fatalf("want a conflict error, got %v", err)
	}
	equal(t, apiErr.Code, "in_use")
	equal(t, apiErr.Param, "x")
	equal(t, apiErr.RequestID, "req_1")
}

func pageOf(n int, ids ...string) reply {
	data := []any{}
	for _, id := range ids {
		data = append(data, charge(id))
	}
	return status(200, map[string]any{"data": data, "total": 3, "page": n, "limit": 2, "pages": 2})
}

func TestPaginatesThroughEveryPage(t *testing.T) {
	c := client(t)
	queue(t, pageOf(1, "a", "b"), pageOf(2, "c"))
	ids := []string{}
	for item, err := range c.Charges.ListAutoPaging(ctx, &acme.ListChargesParams{Limit: acme.Ptr(int64(2))}) {
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, item.ID)
	}
	equalSlices(t, ids, []string{"a", "b", "c"})
	requests := seen(t)
	equal(t, len(requests), 2)
	equalSlices(t, requests[1].query("page"), []string{"2"})
	equalSlices(t, requests[1].query("limit"), []string{"2"})
}

func TestReturnsOnePageWithItsCounters(t *testing.T) {
	c := client(t)
	queue(t, status(200, map[string]any{"data": []any{charge("a")}, "total": 7, "page": 1, "limit": 1, "pages": 7}))
	page, err := c.Charges.List(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	equal(t, len(page.Data), 1)
	equal(t, page.Total, int64(7))
	equal(t, page.Pages, int64(7))
	equal(t, page.HasNextPage(), true)
}

func TestReturnsTheHTTPExchangeWithTheResult(t *testing.T) {
	c := client(t)
	queue(t, ok(charge("ch_1")))
	var response acme.Response
	got, err := c.Charges.Retrieve(ctx, "ch_1", acme.WithResponseInto(&response))
	if err != nil {
		t.Fatal(err)
	}
	equal(t, got.ID, "ch_1")
	equal(t, response.StatusCode, 200)
	equal(t, response.RequestID, "req_1")
}

func TestDeletesWithAnEmptyResponse(t *testing.T) {
	c := client(t)
	queue(t, status(204, nil))
	if err := c.Charges.Delete(ctx, "ch_1"); err != nil {
		t.Fatal(err)
	}
	equal(t, seen(t)[0].Method, "DELETE")
}

func TestStopsWhenTheContextIsCanceled(t *testing.T) {
	c := client(t)
	canceled, cancel := context.WithCancel(ctx)
	cancel()
	_, err := c.Charges.Retrieve(canceled, "ch_1")
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("want context.Canceled, got %v", err)
	}
}

var event = []byte(`{"id":"evt_1","type":"charge.succeeded","data":{"id":"ch_1"}}`)

func sign(secret string, payload []byte) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write(payload)
	return hex.EncodeToString(mac.Sum(nil))
}

func timestamped(secret string, at int64) string {
	return fmt.Sprintf("t=%d,v1=%s", at, sign(secret, append([]byte(fmt.Sprintf("%d.", at)), event...)))
}

func TestWebhooksAcceptATimestampedSignatureAndParseTheEvent(t *testing.T) {
	type payload struct {
		ID   string `json:"id"`
		Data struct {
			ID string `json:"id"`
		} `json:"data"`
	}
	got, err := acme.ConstructWebhookEvent[payload](event, timestamped("whsec_1", time.Now().Unix()), "whsec_1")
	if err != nil {
		t.Fatal(err)
	}
	equal(t, got.ID, "evt_1")
	equal(t, got.Data.ID, "ch_1")
}

func TestWebhooksReadHeadersAndAcceptAnySecretDuringRotation(t *testing.T) {
	header := http.Header{}
	header.Set("Acme-Signature", timestamped("whsec_new", time.Now().Unix()))
	if err := acme.VerifyWebhookSignature(event, acme.WebhookSignature(header), "whsec_old", "whsec_new"); err != nil {
		t.Fatal(err)
	}
}

func TestWebhooksRejectStaleTamperedAndMissingSignatures(t *testing.T) {
	now := time.Now().Unix()
	checks := []struct {
		payload   []byte
		signature string
		secret    string
		message   string
	}{
		{event, timestamped("whsec_1", now-3600), "whsec_1", "tolerance"},
		{[]byte("{}"), timestamped("whsec_1", now), "whsec_1", "does not match"},
		{event, "", "whsec_1", "missing"},
		{event, timestamped("whsec_1", now), "wrong", "does not match"},
	}
	for _, check := range checks {
		err := acme.VerifyWebhookSignature(check.payload, check.signature, check.secret)
		var signature *acme.WebhookSignatureError
		if !errors.As(err, &signature) || !strings.Contains(strings.ToLower(err.Error()), check.message) {
			t.Fatalf("want a signature error about %q, got %v", check.message, err)
		}
	}
}

func TestWebhooksAcceptTheLegacyHexSignature(t *testing.T) {
	if err := acme.VerifyWebhookSignature(event, "sha256="+sign("whsec_1", event), "whsec_1"); err != nil {
		t.Fatal(err)
	}
}
