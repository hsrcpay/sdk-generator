{{ header }}

package {{ package_name }}

import "encoding/json"

// Version of this SDK, sent in the `User-Agent` header.
const Version = {{ version | tojson }} // x-release-please-version

var userAgent = {{ user_agent | tojson }} + "/" + Version

// Ptr returns a pointer to v, for optional fields: `Limit: {{ package_name }}.Ptr(int64(10))`.
func Ptr[T any](v T) *T { return &v }

// Nullable is an optional field that can also be sent as JSON null. The zero value is not sent.
type Nullable[T any] struct {
	Value T
	// Valid is false for null.
	Valid bool
	// Set is false when the field is left out.
	Set bool
}

// Null returns a Nullable that is sent as JSON null.
func Null[T any]() Nullable[T] { return Nullable[T]{Set: true} }

// NullableOf returns a Nullable that is sent as v.
func NullableOf[T any](v T) Nullable[T] { return Nullable[T]{Value: v, Valid: true, Set: true} }

// IsZero reports whether the field is left out (used by `omitzero`).
func (n Nullable[T]) IsZero() bool { return !n.Set }

// MarshalJSON writes the value or null.
func (n Nullable[T]) MarshalJSON() ([]byte, error) {
	if !n.Valid {
		return []byte("null"), nil
	}
	return json.Marshal(n.Value)
}

// UnmarshalJSON reads the value or null.
func (n *Nullable[T]) UnmarshalJSON(data []byte) error {
	n.Set = true
	if string(data) == "null" {
		n.Valid = false
		return nil
	}
	n.Valid = true
	return json.Unmarshal(data, &n.Value)
}

func (n Nullable[T]) queryValue() (any, bool) { return n.Value, n.Set && n.Valid }

// Metadata is your key-value data on an object.
type Metadata = map[string]any

// Page is one page of a list. Walk every item of every page with the ListAutoPaging methods.
type Page[T any] struct {
	// Data holds the items of this page.
	Data []T `json:"{{ page_items }}"`
{% for f in page_fields %}
	{{ f | pascal }} int64 `json:"{{ f }}"`
{% endfor %}
}

// HasNextPage reports whether a page follows this one.
func (p *Page[T]) HasNextPage() bool { return len(p.Data) > 0 && p.Page < p.Pages }
