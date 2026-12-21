{{ header }}
"""Webhook signature verification.

Accepted formats, in order:
{% for s in webhooks.schemes %}
{% if s == "timestamped" %}
- `t=<unix seconds>,v1=<hex>`: HMAC-SHA256 of `<t>.<body>`, at most `tolerance` seconds old; several `v1=` are allowed.
{% elif s == "hex" %}
- `sha256=<hex>`: HMAC-SHA256 of the body.
{% endif %}
{% endfor %}
"""

from __future__ import annotations

import hashlib
import hmac
import json
import time
from typing import Any, Dict, Mapping, Optional, Sequence, Union

from ._errors import {{ prefix }}Error, WebhookSignatureError

__all__ = [
    "DEFAULT_TOLERANCE",
    "SIGNATURE_HEADERS",
    "WebhookSignatureError",
    "construct_event",
    "verify_signature",
]

#: Headers that carry the signature of a delivery, in the order they are read.
SIGNATURE_HEADERS = ({% for h in webhooks.headers %}{{ h | tojson }}, {% endfor %})
#: Largest accepted age of a timestamped signature, in seconds.
DEFAULT_TOLERANCE = {{ webhooks.tolerance_seconds }}

Payload = Union[str, bytes, bytearray]
Signature = Union[str, Mapping[str, Any], None]


def _bytes(payload: Payload) -> bytes:
    return payload.encode() if isinstance(payload, str) else bytes(payload)


def _hmac_hex(secret: str, data: bytes) -> str:
    return hmac.new(secret.encode(), data, hashlib.sha256).hexdigest()


def _header(signature: Signature) -> Optional[str]:
    if signature is None:
        return None
    if isinstance(signature, str):
        return signature or None
    lowered = {str(k).lower(): v for k, v in signature.items()}
    for name in SIGNATURE_HEADERS:
        value = lowered.get(name.lower())
        first = value[0] if isinstance(value, (list, tuple)) and value else value
        if isinstance(first, str) and first != "":
            return first
    return None


def verify_signature(
    payload: Payload,
    signature: Signature,
    secret: Union[str, Sequence[str]],
    *,
    tolerance: Optional[int] = None,
    now: Optional[int] = None,
) -> None:
    """Checks the signature of a delivery. Raises `WebhookSignatureError` when it does not verify.

    `payload` is the raw request body, exactly as received; a re-serialized object does not verify. `signature` is the
    signature header value or the request headers. Several secrets are accepted while you rotate them.
    """
    header = _header(signature)
    if not header:
        raise WebhookSignatureError("Missing webhook signature header")
    secrets = [secret] if isinstance(secret, str) else list(secret)
    if not secrets or any(not isinstance(s, str) or s == "" for s in secrets):
        raise WebhookSignatureError("A webhook signing secret is required")
    body = _bytes(payload)
{% if "timestamped" in webhooks.schemes %}
    parts = [part.strip().split("=", 1) for part in header.split(",")]
    timestamp = next((p[1] for p in parts if p[0] == "t" and len(p) == 2), None)
    signatures = [p[1] if len(p) == 2 else "" for p in parts if p[0] == "v1"]
    if timestamp is not None and signatures:
        try:
            t = int(timestamp)
        except ValueError:
            raise WebhookSignatureError("Malformed webhook signature timestamp") from None
        current = int(time.time()) if now is None else now
        if abs(current - t) > (DEFAULT_TOLERANCE if tolerance is None else tolerance):
            raise WebhookSignatureError("Webhook signature timestamp is outside the tolerance")
        signed = f"{timestamp}.".encode() + body
        for key in secrets:
            expected = _hmac_hex(key, signed)
            if any(hmac.compare_digest(expected, s) for s in signatures):
                return
        raise WebhookSignatureError("Webhook signature does not match the payload")
{% endif %}
{% if "hex" in webhooks.schemes %}
    if header.startswith("sha256="):
        for key in secrets:
            if hmac.compare_digest(f"sha256={_hmac_hex(key, body)}", header):
                return
        raise WebhookSignatureError("Webhook signature does not match the payload")
{% endif %}
    raise WebhookSignatureError("Unrecognized webhook signature format")


def construct_event(
    payload: Payload,
    signature: Signature,
    secret: Union[str, Sequence[str]],
    *,
    tolerance: Optional[int] = None,
    now: Optional[int] = None,
) -> Dict[str, Any]:
    """Verifies the signature, then parses the body. Raises `WebhookSignatureError`, or `{{ prefix }}Error` (not JSON)."""
    verify_signature(payload, signature, secret, tolerance=tolerance, now=now)
    try:
        event = json.loads(_bytes(payload))
    except ValueError as error:
        raise {{ prefix }}Error("Webhook body is not valid JSON") from error
    if not isinstance(event, dict):
        raise {{ prefix }}Error("Webhook body is not a JSON object")
    return event
