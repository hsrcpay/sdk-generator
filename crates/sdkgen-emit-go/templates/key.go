{{ header }}

package {{ package_name }}

import (
	"fmt"
	"strings"
)

// KeyKind is a kind of API key.
type KeyKind string

// Kinds of API keys.
const (
{% for k in keys %}
	{{ k.const }} KeyKind = {{ k.name | tojson }}
{% endfor %}
)

// prefixWindow: the API recognises a key by its prefix appearing within its first {{ auth.prefix_window }} characters.
const prefixWindow = {{ auth.prefix_window }}

// DetectKeyKind returns the kind of a key, or "" when no known prefix appears.
func DetectKeyKind(apiKey string) KeyKind {
	head := apiKey
	if len(head) > prefixWindow {
		head = head[:prefixWindow]
	}
{% for k in keys %}
	if {% for p in k.prefixes %}{% if not loop.first %} || {% endif %}strings.Contains(head, {{ p | tojson }}){% endfor %} {
		return {{ k.const }}
	}
{% endfor %}
	return ""
}
{% if auth.test_marker %}

// IsTestKey reports whether a key is a sandbox key (it contains `{{ auth.test_marker }}`).
func IsTestKey(apiKey string) bool {
	return strings.Contains(apiKey, {{ auth.test_marker | tojson }})
}
{% endif %}

var keyExamples = map[KeyKind]string{
{% for k in keys %}
	{{ k.const }}: {{ k.example | tojson }},
{% endfor %}
}

var clientForKey = map[KeyKind]string{
{% for k in keys %}{% if k.client %}
	{{ k.const }}: {{ k.client | tojson }},
{% endif %}{% endfor %}
}

var browserSafe = map[KeyKind]bool{
{% for k in keys %}{% if k.browser_safe %}
	{{ k.const }}: true,
{% endif %}{% endfor %}
}

// checkKey trims the key and checks that it is present and of the expected kind.
func checkKey(apiKey string, expected KeyKind, client, option string) (string, error) {
	key := strings.TrimSpace(apiKey)
	if key == "" {
		return "", &ValidationError{Label: client + " arguments", Issues: []string{option + " is required"}}
	}
	if expected == "" {
		return key, nil
	}
	actual := DetectKeyKind(key)
	if actual == expected {
		return key, nil
	}
	example := keyExamples[expected]
	var issue string
	switch {
	case actual == "":
		issue = fmt.Sprintf("%s needs a %s API key (%s)", client, expected, example)
	case browserSafe[expected] && !browserSafe[actual]:
		issue = fmt.Sprintf("%s needs a %s key (%s). Never use a %s key in client-side code.", client, expected, example, actual)
	default:
		issue = fmt.Sprintf("%s needs a %s key (%s). This is a %s key", client, expected, example, actual)
		if other := clientForKey[actual]; other != "" {
			issue += ": use " + other
		}
		issue += "."
	}
	return "", &ValidationError{Label: client + " arguments", Issues: []string{issue}}
}
