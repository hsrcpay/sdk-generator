{{ header }}

package {{ package_name }}

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"
)

// Error is a non-2xx answer of the API. Match a status class with errors.Is (`errors.Is(err, {{ package_name }}.ErrNotFound)`)
// and read the fields with errors.As.
type Error struct {
	StatusCode int
	Message    string
	// Type is the error category from `error.type` (`invalid_request`, `card_error`, ...), when the API sent one.
	Type string
	// Code is the machine-readable reason from `error.code` (`card_declined`, ...). Compare with the ErrorCode constants.
	Code string
	// Param is the request field the error is about, from `error.param`.
	Param   string
	Details any
	Body    any
	// RequestID is the `{{ http.request_id_header }}` of the request. Include it when you contact support.
	RequestID string
	// RetryAfter is the `Retry-After` response header.
	RetryAfter *time.Duration
	Header     http.Header
}

func (e *Error) Error() string {
	text := fmt.Sprintf("{{ project.slug }}: %d %s", e.StatusCode, e.Message)
	if e.RequestID != "" {
		text += " (request " + e.RequestID + ")"
	}
	return text
}

// Is matches the status classes (ErrNotFound, ErrRateLimit, ...).
func (e *Error) Is(target error) bool {
	class, ok := target.(*statusClass)
	return ok && e.StatusCode >= class.min && e.StatusCode <= class.max
}

// Kind is the stable category of the error.
func (e *Error) Kind() ErrorKind {
	switch {
	case e.StatusCode == 401:
		return ErrorKindAuthentication
	case e.StatusCode == 403:
		return ErrorKindPermission
	case e.StatusCode == 404:
		return ErrorKindNotFound
	case e.StatusCode == 409:
		return ErrorKindConflict
	case e.StatusCode == 429:
		return ErrorKindRateLimited
	case e.StatusCode >= 500:
		return ErrorKindServer
	case e.StatusCode >= 400:
		return ErrorKindInvalidRequest
	}
	return ErrorKindUnknown
}

type statusClass struct {
	name     string
	min, max int
}

func (c *statusClass) Error() string { return c.name }

// Status classes of Error, for errors.Is.
var (
{% for e in error_classes %}
	// {{ e.go_name }}: {{ e.doc }}
	{{ e.go_name }} error = &statusClass{name: {{ e.name | tojson }}, min: {{ e.min }}, max: {{ e.max }}}
{% endfor %}
)
{% if error_codes %}

// Machine-readable error codes the API documents. Other codes can appear; compare with Error.Code.
const (
{% for c in error_codes %}
	{{ c.const }} = {{ c.value | tojson }}
{% endfor %}
)
{% endif %}

// ConnectionError means the request never produced a usable HTTP response (DNS, socket, TLS, malformed body).
type ConnectionError struct {
	Err error
	// IdempotencyKey is the key the call was sent with, if any. The API may have applied the call: repeat it with
	// WithIdempotencyKey(err.IdempotencyKey), so it is not applied twice.
	IdempotencyKey string
}

func (e *ConnectionError) Error() string { return "{{ project.slug }}: connection failed: " + e.Err.Error() }
func (e *ConnectionError) Unwrap() error { return e.Err }

// TimeoutError means an attempt took longer than the timeout.
type TimeoutError struct {
	Timeout time.Duration
	Err     error
	// IdempotencyKey is the key the call was sent with, if any. The API may have applied the call: repeat it with
	// WithIdempotencyKey(err.IdempotencyKey), so it is not applied twice.
	IdempotencyKey string
}

func (e *TimeoutError) Error() string {
	return fmt.Sprintf("{{ project.slug }}: request timed out after %s", e.Timeout)
}
func (e *TimeoutError) Unwrap() error { return e.Err }

// OutcomeUnknownError means the API is still working on an earlier request with this idempotency key, so nobody knows yet
// whether the call went through. It is not a refusal: a new call without the key can apply the change twice. Repeat the
// call with WithIdempotencyKey(err.IdempotencyKey) to get the outcome.
type OutcomeUnknownError struct {
	IdempotencyKey string
	// Response is the API's last answer. It is not unwrapped, so errors.Is(err, ErrConflict) stays false.
	Response *Error
}

func (e *OutcomeUnknownError) Error() string {
	return "{{ project.slug }}: the outcome is not known yet: a request with idempotency key " + e.IdempotencyKey +
		" is still running; repeat the call with the same key"
}

// ValidationError is returned before any request is sent when the arguments violate the API contract.
type ValidationError struct {
	Label  string
	Issues []string
}

func (e *ValidationError) Error() string {
	return "{{ project.slug }}: invalid " + e.Label + ": " + strings.Join(e.Issues, "; ")
}

// WebhookSignatureError means a webhook signature is missing, malformed, too old or does not match.
type WebhookSignatureError struct{ Message string }

func (e *WebhookSignatureError) Error() string { return "{{ project.slug }}: webhook signature: " + e.Message }

// ErrorKind is a stable category of the errors this SDK returns.
type ErrorKind string

// Error kinds, from KindOf.
const (
	ErrorKindValidation       ErrorKind = "validation"
	ErrorKindInvalidRequest   ErrorKind = "invalid_request"
	ErrorKindAuthentication   ErrorKind = "authentication"
	ErrorKindPermission       ErrorKind = "permission"
	ErrorKindNotFound         ErrorKind = "not_found"
	ErrorKindConflict         ErrorKind = "conflict"
	ErrorKindRateLimited      ErrorKind = "rate_limited"
	ErrorKindServer           ErrorKind = "server"
	ErrorKindNetwork          ErrorKind = "network"
	ErrorKindTimeout          ErrorKind = "timeout"
	// ErrorKindOutcomeUnknown: a request with the same idempotency key is still running. Repeat the call with that key only.
	ErrorKindOutcomeUnknown   ErrorKind = "outcome_unknown"
	ErrorKindWebhookSignature ErrorKind = "webhook_signature"
	ErrorKindUnknown          ErrorKind = "unknown"
)

// KindOf maps any error this SDK returned to its category.
func KindOf(err error) ErrorKind {
	var api *Error
	var timeout *TimeoutError
	var connection *ConnectionError
	var unknown *OutcomeUnknownError
	var validation *ValidationError
	var webhook *WebhookSignatureError
	switch {
	case errors.As(err, &api):
		return api.Kind()
	case errors.As(err, &timeout):
		return ErrorKindTimeout
	case errors.As(err, &connection):
		return ErrorKindNetwork
	case errors.As(err, &unknown):
		return ErrorKindOutcomeUnknown
	case errors.As(err, &validation):
		return ErrorKindValidation
	case errors.As(err, &webhook):
		return ErrorKindWebhookSignature
	}
	return ErrorKindUnknown
}

// IsRetryable reports whether repeating the same call can succeed without changing it.
func IsRetryable(err error) bool {
	var api *Error
	if errors.As(err, &api) {
		return retryableStatus[api.StatusCode]
	}
	switch KindOf(err) {
	case ErrorKindTimeout, ErrorKindNetwork:
		return true
	}
	return false
}

func text(value any) string {
	if s, ok := value.(string); ok {
		return s
	}
	return ""
}

func firstText(values ...string) string {
	for _, v := range values {
		if v != "" {
			return v
		}
	}
	return ""
}

// newAPIError reads `{"error": {"type", "code", "message", "param", "request_id"}}`, and also the older shapes
// (`error.details.code`, a bare `{"code", "field"}`, or `error` as a string).
func newAPIError(res *Response) *Error {
	var body any
	if err := json.Unmarshal(res.Body, &body); err != nil {
		raw := string(res.Body)
		if len(raw) > 200 {
			raw = raw[:200]
		}
		body = raw
	}
	record, _ := body.(map[string]any)
	envelope, _ := record["error"].(map[string]any)
	details, _ := envelope["details"].(map[string]any)
	code := firstText(text(envelope["code"]), text(details["code"]), text(record["code"]))
	message := firstText(text(envelope["message"]), text(record["message"]), text(record["error"]))
	if record == nil {
		message = firstText(text(body), message)
	}
	message = firstText(message, code, fmt.Sprintf("Request failed with status %d", res.StatusCode))
	return &Error{
		StatusCode: res.StatusCode,
		Message:    message,
		Type:       text(envelope["type"]),
		Code:       code,
		Param:      firstText(text(envelope["param"]), text(details["field"]), text(record["field"])),
		Details:    envelope["details"],
		Body:       body,
		RequestID:  firstText(text(envelope["request_id"]), res.RequestID),
		RetryAfter: parseRetryAfter(res.Header),
		Header:     res.Header,
	}
}
