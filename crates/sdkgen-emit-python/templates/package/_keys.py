{{ header }}
"""API key kinds and the checks a client runs on its key."""

from __future__ import annotations

import os
from typing import Dict, FrozenSet, Optional, Tuple

from ._errors import ValidationError

#: The environment variable the server-side clients read when no key is given.
API_KEY_ENV = {{ project.api_key_env | tojson }}

#: The API recognises a key by its prefix appearing within its first {{ auth.prefix_window }} characters.
PREFIX_WINDOW = {{ auth.prefix_window }}


class KeyKind:
    """Kinds of API keys."""

{% for k in keys %}
    {{ k.const }} = {{ k.name | tojson }}
{% endfor %}
{% if not keys %}
    pass
{% endif %}

_PREFIXES: Dict[str, Tuple[str, ...]] = {
{% for k in keys %}
    {{ k.name | tojson }}: ({% for p in k.prefixes %}{{ p | tojson }}, {% endfor %}),
{% endfor %}
}
_EXAMPLES: Dict[str, str] = {
{% for k in keys %}
    {{ k.name | tojson }}: {{ k.example | tojson }},
{% endfor %}
}
_CLIENT_FOR_KEY: Dict[str, str] = {
{% for k in keys %}{% if k.client %}
    {{ k.name | tojson }}: {{ k.client | tojson }},
{% endif %}{% endfor %}
}
_BROWSER_SAFE: FrozenSet[str] = frozenset([{% for k in keys %}{% if k.browser_safe %}{{ k.name | tojson }}, {% endif %}{% endfor %}])


def detect_key_kind(api_key: str) -> Optional[str]:
    """Kind of a key (a `KeyKind` value), or `None` when no known prefix appears."""
    head = api_key[:PREFIX_WINDOW]
    for kind, prefixes in _PREFIXES.items():
        if any(prefix in head for prefix in prefixes):
            return kind
    return None
{% if auth.test_marker %}


def is_test_key(api_key: str) -> bool:
    """Sandbox keys carry `{{ auth.test_marker }}`; the API resolves the sandbox from the key itself."""
    return {{ auth.test_marker | tojson }} in api_key
{% endif %}


def resolve_key(api_key: Optional[str], expected: Optional[str], client: str, option: str, from_env: bool) -> str:
    """The trimmed key, after checking that it is present and of the expected kind."""
    if api_key is None and from_env:
        api_key = os.environ.get(API_KEY_ENV)
    if not isinstance(api_key, str) or api_key.strip() == "":
        hint = f" (or set {API_KEY_ENV})" if from_env else ""
        raise ValidationError(f"{client} arguments", [f"{option} is required{hint}"])
    key = api_key.strip()
    if expected is not None:
        kind = detect_key_kind(key)
        if kind != expected:
            raise ValidationError(f"{client} arguments", [_mismatch(client, expected, kind)])
    return key


def _mismatch(client: str, expected: str, actual: Optional[str]) -> str:
    example = _EXAMPLES.get(expected, "")
    if actual is None:
        return f"{client} needs a {expected} API key ({example})"
    if expected in _BROWSER_SAFE and actual not in _BROWSER_SAFE:
        return f"{client} needs a {expected} key ({example}). Never use a {actual} key in client-side code."
    other = _CLIENT_FOR_KEY.get(actual)
    use = f": use {other}" if other else ""
    return f"{client} needs a {expected} key ({example}). This is a {actual} key{use}."
