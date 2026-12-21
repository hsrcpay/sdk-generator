{{ header }}

package {{ package_name }}

import (
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"math"
	"net/http"
	"strconv"
	"strings"
	"time"
)

// WebhookSignatureHeaders are the headers that carry the signature of a delivery, in the order they are read.
var WebhookSignatureHeaders = []string{ {%- for h in webhooks.headers %}{{ h | tojson }}{% if not loop.last %}, {% endif %}{% endfor -%} }

// DefaultWebhookTolerance is the largest accepted age of a timestamped signature.
const DefaultWebhookTolerance = {{ webhooks.tolerance_seconds }} * time.Second

// WebhookSignature returns the signature header of a delivery from its request headers.
func WebhookSignature(header http.Header) string {
	for _, name := range WebhookSignatureHeaders {
		if value := header.Get(name); value != "" {
			return value
		}
	}
	return ""
}

func hmacHex(secret string, parts ...[]byte) string {
	mac := hmac.New(sha256.New, []byte(secret))
	for _, part := range parts {
		mac.Write(part)
	}
	return hex.EncodeToString(mac.Sum(nil))
}

// VerifyWebhookSignature checks the signature of a delivery. payload is the raw request body, exactly as received;
// signature is the header value (see WebhookSignature). Several secrets are accepted while you rotate them.
// Accepted formats, in order:{% for s in webhooks.schemes %}{% if s == "timestamped" %} `t=<unix>,v1=<hex>` (HMAC-SHA256 of `<t>.<body>`, at most DefaultWebhookTolerance old){% elif s == "hex" %}; `sha256=<hex>` (HMAC-SHA256 of the body){% endif %}{% endfor %}.
func VerifyWebhookSignature(payload []byte, signature string, secrets ...string) error {
	return VerifyWebhookSignatureAt(payload, signature, DefaultWebhookTolerance, time.Now(), secrets...)
}

// VerifyWebhookSignatureAt is VerifyWebhookSignature with an explicit tolerance and current time.
func VerifyWebhookSignatureAt(payload []byte, signature string, tolerance time.Duration, now time.Time, secrets ...string) error {
	header := strings.TrimSpace(signature)
	if header == "" {
		return &WebhookSignatureError{Message: "missing webhook signature header"}
	}
	if len(secrets) == 0 {
		return &WebhookSignatureError{Message: "a webhook signing secret is required"}
	}
	for _, secret := range secrets {
		if secret == "" {
			return &WebhookSignatureError{Message: "a webhook signing secret is required"}
		}
	}
{% if "timestamped" in webhooks.schemes %}
	var timestamp string
	var signatures []string
	for _, part := range strings.Split(header, ",") {
		key, value, _ := strings.Cut(strings.TrimSpace(part), "=")
		switch key {
		case "t":
			timestamp = value
		case "v1":
			signatures = append(signatures, value)
		}
	}
	if timestamp != "" && len(signatures) > 0 {
		t, err := strconv.ParseInt(timestamp, 10, 64)
		if err != nil {
			return &WebhookSignatureError{Message: "malformed webhook signature timestamp"}
		}
		if math.Abs(float64(now.Unix()-t)) > tolerance.Seconds() {
			return &WebhookSignatureError{Message: "webhook signature timestamp is outside the tolerance"}
		}
		for _, secret := range secrets {
			expected := hmacHex(secret, []byte(timestamp+"."), payload)
			for _, candidate := range signatures {
				if hmac.Equal([]byte(expected), []byte(candidate)) {
					return nil
				}
			}
		}
		return &WebhookSignatureError{Message: "webhook signature does not match the payload"}
	}
{% endif %}
{% if "hex" in webhooks.schemes %}
	if strings.HasPrefix(header, "sha256=") {
		for _, secret := range secrets {
			if hmac.Equal([]byte("sha256="+hmacHex(secret, payload)), []byte(header)) {
				return nil
			}
		}
		return &WebhookSignatureError{Message: "webhook signature does not match the payload"}
	}
{% endif %}
	return &WebhookSignatureError{Message: "unrecognized webhook signature format"}
}

// ConstructWebhookEvent verifies the signature, then decodes the body into T (a struct of yours, or map[string]any).
func ConstructWebhookEvent[T any](payload []byte, signature string, secrets ...string) (T, error) {
	var event T
	if err := VerifyWebhookSignature(payload, signature, secrets...); err != nil {
		return event, err
	}
	if err := json.Unmarshal(payload, &event); err != nil {
		return event, &WebhookSignatureError{Message: "webhook body is not valid JSON: " + err.Error()}
	}
	return event, nil
}
