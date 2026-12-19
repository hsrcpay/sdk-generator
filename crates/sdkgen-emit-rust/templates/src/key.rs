{{ header }}
//! API key inspection: which kind of key a string is{% if auth.test_marker %}, and which mode it selects{% endif %}.

/// The API recognises a key by its prefix within its first {{ auth.prefix_window }} characters.
const PREFIX_WINDOW: usize = {{ auth.prefix_window }};

/// The kinds of API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyKind {
{% for k in keys %}
    /// `{{ k.example }}`.
    {{ k.variant }},
{% endfor %}
}

impl KeyKind {
    /// Detects the kind of an API key, or `None` when the value is not an API key.
    pub fn detect(api_key: &str) -> Option<KeyKind> {
        let head: String = api_key.chars().take(PREFIX_WINDOW).collect();
{% for k in keys %}
        if {% for p in k.prefixes %}{% if not loop.first %} || {% endif %}head.contains({{ p | tojson }}){% endfor %} {
            return Some(KeyKind::{{ k.variant }});
        }
{% endfor %}
        None
    }

    /// Lowercase name (`{{ keys[0].name if keys else "secret" }}`).
    pub fn as_str(self) -> &'static str {
        match self {
{% for k in keys %}
            KeyKind::{{ k.variant }} => {{ k.name | tojson }},
{% endfor %}
        }
    }

    pub(crate) fn example(self) -> &'static str {
        match self {
{% for k in keys %}
            KeyKind::{{ k.variant }} => {{ k.example | tojson }},
{% endfor %}
        }
    }
}
{% if auth.test_marker %}

/// Whether a key selects the sandbox: sandbox keys carry `{{ auth.test_marker }}`.
pub fn is_test_key(api_key: &str) -> bool {
    api_key.contains({{ auth.test_marker | tojson }})
}
{% endif %}
