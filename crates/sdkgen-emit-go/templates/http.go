{{ header }}

package {{ package_name }}

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"iter"
	mrand "math/rand/v2"
	"net/http"
	"net/url"
	"reflect"
	"strconv"
	"strings"
	"time"
)

// DefaultBaseURL is the API origin used unless WithBaseURL says otherwise.
const DefaultBaseURL = {{ project.base_url | tojson }}
{% if api_version.header %}

// APIVersion is the API version this SDK is built for, sent as `{{ api_version.header }}`.
const APIVersion = {{ api_version.value | tojson }}
{% endif %}

const (
	defaultTimeout    = {{ http.timeout_ms }} * time.Millisecond
	defaultMaxRetries = {{ http.max_retries }}
	defaultRetryDelay = {{ http.retry_delay_ms }} * time.Millisecond
	maxBackoff        = {{ http.max_backoff_ms }} * time.Millisecond
	// keyInUse is the `error.code` of the 409 that says a request with the same idempotency key is still running.
	keyInUse = {{ idempotency.in_use_code | tojson }}
)

var retryableStatus = map[int]bool{ {%- for s in http.retry_statuses %}{{ s }}: true{% if not loop.last %}, {% endif %}{% endfor -%} }

// safeToRepeat holds the methods whose repetition never changes the outcome beyond the first success (RFC 9110).
var safeToRepeat = map[string]bool{"GET": true, "PUT": true, "DELETE": true}
{% if idempotency.auto %}

// autoIdempotent holds the methods that get an automatic idempotency key.
var autoIdempotent = map[string]bool{ {%- for m in idempotency.methods %}{{ m | upper | tojson }}: true{% if not loop.last %}, {% endif %}{% endfor -%} }
{% endif %}

// Option changes a setting of a client (given to the constructor) or of one call (given to a method).
type Option func(*settings)

type settings struct {
	baseURL        string
	timeout        time.Duration
	timeoutSet     bool // false: the endpoint's own timeout or defaultTimeout
	maxRetries     int
	retryDelay     time.Duration
{% if api_version.header %}
	apiVersion     string
{% endif %}
	headers        http.Header
	httpClient     *http.Client
	idempotencyKey string
	responseInto   *Response
}

// WithBaseURL sets the API origin. Paths such as /v1/... are appended.
func WithBaseURL(baseURL string) Option {
	return func(s *settings) { s.baseURL = strings.TrimRight(baseURL, "/") }
}

// WithTimeout sets the timeout of each attempt. Default: {{ http.timeout_ms }} ms, longer for the calls that need it.
func WithTimeout(timeout time.Duration) Option {
	return func(s *settings) { s.timeout, s.timeoutSet = timeout, true }
}

// WithMaxRetries sets how many times a failed call is repeated when that is safe. Default: {{ http.max_retries }}. 0 turns
// retries off. An attempt is repeated after a network failure, a timeout or one of the statuses {{ http.retry_statuses | join(", ") }}.
func WithMaxRetries(maxRetries int) Option {
	return func(s *settings) { s.maxRetries = maxRetries }
}

// WithRetryDelay sets the base delay of the exponential backoff between attempts. Default: {{ http.retry_delay_ms }} ms.
func WithRetryDelay(delay time.Duration) Option {
	return func(s *settings) { s.retryDelay = delay }
}
{% if api_version.header %}

// WithAPIVersion sets the API version to request. Default: APIVersion, the version the types of this SDK describe.
func WithAPIVersion(version string) Option {
	return func(s *settings) { s.apiVersion = version }
}
{% endif %}

// WithHeader adds a header to every request (client option) or to one call.
func WithHeader(name, value string) Option {
	return func(s *settings) {
		s.headers = s.headers.Clone()
		if s.headers == nil {
			s.headers = http.Header{}
		}
		s.headers.Set(name, value)
	}
}

// WithHTTPClient sets the *http.Client that sends the requests (proxies, transports, tests).
func WithHTTPClient(client *http.Client) Option {
	return func(s *settings) { s.httpClient = client }
}

// WithIdempotencyKey sets the `{{ http.idempotency_header }}` of a call.
{% if idempotency.auto %}
// The SDK creates one for every {{ idempotency.methods | join("/") }} call when you give none, and reuses it on retries, so a
// retried call is applied once.
{% endif %}
func WithIdempotencyKey(key string) Option {
	return func(s *settings) { s.idempotencyKey = key }
}

// WithResponseInto stores the HTTP exchange of a call (status, headers, request id) in *response.
func WithResponseInto(response *Response) Option {
	return func(s *settings) { s.responseInto = response }
}

// Response is the HTTP exchange behind a result, from WithResponseInto.
type Response struct {
	StatusCode int
	Header     http.Header
	// RequestID is the `{{ http.request_id_header }}` response header.
	RequestID string
	Body      []byte
}

// NewIdempotencyKey returns a new idempotency key: `{{ idempotency.key_prefix }}` + a random UUID.
func NewIdempotencyKey() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("{{ idempotency.key_prefix }}%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}

type httpClient struct {
	apiKey   string
	settings settings
}

func newHTTPClient(apiKey string, opts []Option) (*httpClient, error) {
	s := settings{
		baseURL:    DefaultBaseURL,
		maxRetries: defaultMaxRetries,
		retryDelay: defaultRetryDelay,
{% if api_version.header %}
		apiVersion: APIVersion,
{% endif %}
		httpClient: http.DefaultClient,
	}
	for _, opt := range opts {
		opt(&s)
	}
	if s.timeoutSet && s.timeout <= 0 {
		return nil, &ValidationError{Label: "client options", Issues: []string{"timeout must be greater than zero"}}
	}
	if s.maxRetries < 0 {
		return nil, &ValidationError{Label: "client options", Issues: []string{"max retries must not be negative"}}
	}
	return &httpClient{apiKey: apiKey, settings: s}, nil
}

// request is one API call, before it is sent.
type request struct {
	method     string
	path       string
	query      url.Values
	body       any
	hasBody    bool
	idempotent bool
	noRetry    bool
	// timeoutMS is the timeout of an endpoint that needs another one than the SDK default. WithTimeout wins.
	timeoutMS int64
}

// pathFor fills the `{}` placeholders of a path with escaped, non-empty segments.
func pathFor(template string, names []string, values ...string) (string, error) {
	path := template
	for i, value := range values {
		if strings.TrimSpace(value) == "" {
			return "", &ValidationError{Label: names[i] + " argument", Issues: []string{names[i] + " must be a non-empty string"}}
		}
		path = strings.Replace(path, "{}", url.PathEscape(value), 1)
	}
	return path, nil
}

// nestedIssues validates an object inside the arguments (a model or a union variant). label is its field path.
func nestedIssues(label string, value any) []string {
	v, ok := value.(interface{ validate() []string })
	if rv := reflect.ValueOf(value); !ok || (rv.Kind() == reflect.Pointer && rv.IsNil()) {
		return nil
	}
	issues := v.validate()
	for i, issue := range issues {
		issues[i] = label + "." + issue
	}
	return issues
}

// addQuery adds a query parameter. Only unset values (nil, unset Nullable) are left out: false is a filter of its
// own. Slices repeat the parameter.
func addQuery(q url.Values, key string, value any) {
	v := reflect.ValueOf(value)
	for v.IsValid() && (v.Kind() == reflect.Pointer || v.Kind() == reflect.Interface) {
		if v.IsNil() {
			return
		}
		v = v.Elem()
	}
	if !v.IsValid() {
		return
	}
	if n, ok := v.Interface().(interface{ queryValue() (any, bool) }); ok {
		inner, set := n.queryValue()
		if set {
			addQuery(q, key, inner)
		}
		return
	}
	switch v.Kind() {
	case reflect.Slice, reflect.Array:
		for i := 0; i < v.Len(); i++ {
			addQuery(q, key, v.Index(i).Interface())
		}
	case reflect.Bool:
		q.Add(key, strconv.FormatBool(v.Bool()))
	case reflect.String:
		q.Add(key, v.String())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		q.Add(key, strconv.FormatInt(v.Int(), 10))
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		q.Add(key, strconv.FormatUint(v.Uint(), 10))
	case reflect.Float32, reflect.Float64:
		q.Add(key, strconv.FormatFloat(v.Float(), 'f', -1, 64))
	default:
		q.Add(key, fmt.Sprint(v.Interface()))
	}
}

func (h *httpClient) settingsFor(opts []Option) settings {
	s := h.settings
	for _, opt := range opts {
		opt(&s)
	}
	return s
}

func (h *httpClient) idempotencyKey(r *request, s settings) string {
	if s.idempotencyKey != "" {
		return s.idempotencyKey
	}
{% if idempotency.auto %}
	if r.idempotent && autoIdempotent[r.method] {
		return NewIdempotencyKey()
	}
{% endif %}
	return ""
}

func (h *httpClient) retries(r *request, key string, s settings) int {
	if r.noRetry {
		return 0
	}
	if !safeToRepeat[r.method] && !(r.idempotent && key != "") {
		return 0
	}
	return s.maxRetries
}

func backoff(s settings, attempt int, retryAfter *time.Duration) time.Duration {
	if retryAfter != nil {
		return *retryAfter
	}
	delay := s.retryDelay * time.Duration(1<<attempt)
	delay += time.Duration(mrand.Int64N(int64(s.retryDelay) + 1))
	if delay > maxBackoff {
		return maxBackoff
	}
	return delay
}

// parseRetryAfter reads `Retry-After` (delta-seconds or HTTP date).
func parseRetryAfter(header http.Header) *time.Duration {
	raw := strings.TrimSpace(header.Get("Retry-After"))
	if raw == "" {
		return nil
	}
	if seconds, err := strconv.ParseFloat(raw, 64); err == nil && seconds >= 0 {
		d := time.Duration(seconds * float64(time.Second))
		return &d
	}
	if at, err := http.ParseTime(raw); err == nil {
		d := time.Until(at)
		if d < 0 {
			d = 0
		}
		return &d
	}
	return nil
}

func sleep(ctx context.Context, d time.Duration) error {
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-timer.C:
		return nil
	}
}

// send performs a call with retries and returns the final successful response.
func (h *httpClient) send(ctx context.Context, r *request, opts []Option) (*Response, error) {
	s := h.settingsFor(opts)
	// One key for every attempt, so a retried call is applied once.
	key := h.idempotencyKey(r, s)
	retries := h.retries(r, key, s)
	if !s.timeoutSet {
		s.timeout = defaultTimeout
		if r.timeoutMS > 0 {
			s.timeout = time.Duration(r.timeoutMS) * time.Millisecond
		}
	}
	var payload []byte
	if r.hasBody {
		var err error
		if payload, err = json.Marshal(r.body); err != nil {
			return nil, &ValidationError{Label: "request body", Issues: []string{err.Error()}}
		}
	}
	target := s.baseURL + r.path
	if len(r.query) > 0 {
		target += "?" + r.query.Encode()
	}
	for attempt := 0; ; attempt++ {
		res, err := h.attempt(ctx, r, s, key, target, payload)
		if err != nil {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			if attempt >= retries {
				return nil, err
			}
			if err := sleep(ctx, backoff(s, attempt, nil)); err != nil {
				return nil, err
			}
			continue
		}
		var unknown *OutcomeUnknownError
		if key != "" && keyInUse != "" && res.StatusCode == http.StatusConflict {
			if apiErr := newAPIError(res); apiErr.Code == keyInUse {
				unknown = &OutcomeUnknownError{IdempotencyKey: key, Response: apiErr}
			}
		}
		if (retryableStatus[res.StatusCode] || unknown != nil) && attempt < retries {
			retryAfter := parseRetryAfter(res.Header)
			// A wait longer than the backoff cap (planned maintenance) is reported instead of slept through.
			if retryAfter == nil || *retryAfter <= maxBackoff {
				if err := sleep(ctx, backoff(s, attempt, retryAfter)); err != nil {
					return nil, err
				}
				continue
			}
		}
		if s.responseInto != nil {
			*s.responseInto = *res
		}
		if unknown != nil {
			return nil, unknown
		}
		if res.StatusCode < 200 || res.StatusCode > 299 {
			return nil, newAPIError(res)
		}
		return res, nil
	}
}

func (h *httpClient) attempt(ctx context.Context, r *request, s settings, key, target string, payload []byte) (*Response, error) {
	ctx, cancel := context.WithTimeout(ctx, s.timeout)
	defer cancel()
	var body io.Reader
	if r.hasBody {
		body = bytes.NewReader(payload)
	}
	req, err := http.NewRequestWithContext(ctx, r.method, target, body)
	if err != nil {
		return nil, &ConnectionError{Err: err}
	}
	for name, values := range s.headers {
		req.Header[name] = append([]string(nil), values...)
	}
	req.Header.Set({{ auth.header | tojson }}, {{ (auth_prefix) | tojson }}+h.apiKey)
	req.Header.Set("Accept", "application/json")
	req.Header.Set("User-Agent", userAgent)
{% if api_version.header %}
	req.Header.Set({{ api_version.header | tojson }}, s.apiVersion)
{% endif %}
	if r.hasBody {
		req.Header.Set("Content-Type", "application/json")
	}
	if key != "" {
		req.Header.Set({{ http.idempotency_header | tojson }}, key)
	}
	res, err := s.httpClient.Do(req)
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) && ctx.Err() != nil {
			return nil, &TimeoutError{Timeout: s.timeout, Err: err, IdempotencyKey: key}
		}
		return nil, &ConnectionError{Err: err, IdempotencyKey: key}
	}
	defer res.Body.Close()
	data, err := io.ReadAll(res.Body)
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) {
			return nil, &TimeoutError{Timeout: s.timeout, Err: err, IdempotencyKey: key}
		}
		return nil, &ConnectionError{Err: err, IdempotencyKey: key}
	}
	return &Response{StatusCode: res.StatusCode, Header: res.Header, RequestID: res.Header.Get({{ http.request_id_header | tojson }}), Body: data}, nil
}

func decode(res *Response, into any) error {
	if err := json.Unmarshal(res.Body, into); err != nil {
		return &ConnectionError{Err: fmt.Errorf("response body is not valid JSON: %w", err)}
	}
	return nil
}

// doData sends a call and decodes the {% if data_field %}`{{ data_field }}` of the envelope{% else %}body{% endif %} into T.
func doData[T any](ctx context.Context, h *httpClient, r *request, opts []Option) (*T, error) {
	res, err := h.send(ctx, r, opts)
	if err != nil {
		return nil, err
	}
	out := new(T)
	if len(bytes.TrimSpace(res.Body)) == 0 {
		return out, nil
	}
{% if data_field %}
	var envelope map[string]json.RawMessage
	if err := decode(res, &envelope); err != nil {
		return nil, err
	}
	if raw, ok := envelope[{{ data_field | tojson }}]; ok {
		if err := json.Unmarshal(raw, out); err != nil {
			return nil, &ConnectionError{Err: fmt.Errorf("unexpected response body: %w", err)}
		}
	}
{% else %}
	if err := decode(res, out); err != nil {
		return nil, err
	}
{% endif %}
	return out, nil
}

// doVoid sends a call and ignores the body.
func doVoid(ctx context.Context, h *httpClient, r *request, opts []Option) error {
	_, err := h.send(ctx, r, opts)
	return err
}

// doRaw sends a call and returns the whole body.
func doRaw(ctx context.Context, h *httpClient, r *request, opts []Option) (json.RawMessage, error) {
	res, err := h.send(ctx, r, opts)
	if err != nil {
		return nil, err
	}
	return json.RawMessage(res.Body), nil
}

// doPage sends a list call and decodes one page.
func doPage[T any](ctx context.Context, h *httpClient, r *request, opts []Option) (*Page[T], error) {
	res, err := h.send(ctx, r, opts)
	if err != nil {
		return nil, err
	}
	page := &Page[T]{}
	if err := decode(res, page); err != nil {
		return nil, err
	}
	return page, nil
}

// autoPage walks every item of every page, fetching pages as needed. It stops at the first error.
func autoPage[T any](ctx context.Context, h *httpClient, r *request, opts []Option) iter.Seq2[T, error] {
	return func(yield func(T, error) bool) {
		current := *r
		for {
			page, err := doPage[T](ctx, h, &current, opts)
			if err != nil {
				var zero T
				yield(zero, err)
				return
			}
			for _, item := range page.Data {
				if !yield(item, nil) {
					return
				}
			}
			if !page.HasNextPage() {
				return
			}
			query := url.Values{}
			for k, v := range current.query {
				query[k] = append([]string(nil), v...)
			}
			query.Set("page", strconv.FormatInt(page.Page+1, 10))
			current.query = query
		}
	}
}
