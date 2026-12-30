{{ header }}
"""Errors raised by the SDK."""

from __future__ import annotations

from typing import Any, Dict, List, Mapping, Optional, Tuple


class {{ prefix }}Error(Exception):
    """Base class of every error the SDK raises."""

    def __init__(self, message: str) -> None:
        super().__init__(message)
        self.message = message
{% if error_codes %}


class ErrorCode:
    """Machine-readable error codes the API documents. Other codes can appear; compare with `error_code`."""

{% for c in error_codes %}
    {{ c.const }} = {{ c.value | tojson }}
{% endfor %}
{% endif %}


class APIError({{ prefix }}Error):
    """The API answered with a non-2xx status. Subclasses tell the common statuses apart."""

    def __init__(
        self,
        message: str,
        *,
        status: int,
        type: Optional[str] = None,  # noqa: A002 - the field of the error envelope
        error_code: Optional[str] = None,
        param: Optional[str] = None,
        details: Any = None,
        body: Any = None,
        request_id: Optional[str] = None,
        retry_after: Optional[float] = None,
        headers: Optional[Mapping[str, str]] = None,
    ) -> None:
        super().__init__(message)
        self.status = status
        #: Error category from `error.type` (`invalid_request`, `card_error`, ...), when the API sent one.
        self.type = type
        #: Machine-readable reason from `error.code` (`card_declined`, `idempotency_key_in_use`, ...).
        self.error_code = error_code
        #: Request field the error is about, from `error.param`.
        self.param = param
        self.details = details
        self.body = body
        #: The `{{ http.request_id_header }}` of the request. Include it when you contact support.
        self.request_id = request_id
        #: The `Retry-After` response header in seconds.
        self.retry_after = retry_after
        self.headers = headers

    def __str__(self) -> str:
        suffix = f" (request {self.request_id})" if self.request_id else ""
        return f"{self.status} {self.message}{suffix}"
{% for e in error_classes %}


class {{ e.name }}(APIError):
    """{{ e.doc }}"""
{% endfor %}


class APIConnectionError({{ prefix }}Error):
    """The request never produced a usable HTTP response (DNS, socket, TLS, malformed body)."""

    def __init__(self, message: str, idempotency_key: Optional[str] = None) -> None:
        super().__init__(message)
        #: The idempotency key the call was sent with, if any. The API may have applied the call: repeat it with
        #: `request_options={"idempotency_key": error.idempotency_key}`, so it is not applied twice.
        self.idempotency_key = idempotency_key


class APITimeoutError(APIConnectionError):
    """An attempt took longer than the timeout."""

    def __init__(self, timeout: float, idempotency_key: Optional[str] = None) -> None:
        super().__init__(f"Request timed out after {timeout}s", idempotency_key)
        self.timeout = timeout


class OutcomeUnknownError({{ prefix }}Error):
    """The API is still working on an earlier request with this idempotency key.

    Nobody knows yet whether the call went through. It is not a refusal: a new call without the key can apply the
    change twice. Repeat the call with `request_options={"idempotency_key": error.idempotency_key}` to get the outcome.
    """

    def __init__(self, idempotency_key: str, api_error: APIError) -> None:
        super().__init__(
            f"The outcome is not known yet: a request with idempotency key {idempotency_key} is still running. "
            "Repeat the call with the same key."
        )
        self.idempotency_key = idempotency_key
        #: The API's last answer.
        self.api_error = api_error


class ValidationError({{ prefix }}Error, ValueError):
    """Raised before any request is sent when the arguments violate the API contract."""

    def __init__(self, label: str, issues: List[str]) -> None:
        super().__init__(f"Invalid {label}: {'; '.join(issues)}")
        self.issues = issues


class WebhookSignatureError({{ prefix }}Error):
    """The webhook signature is missing, malformed, too old or does not match the payload and secret."""


def _text(value: Any) -> Optional[str]:
    return value if isinstance(value, str) and value != "" else None


def make_api_error(
    status: int,
    body: Any,
    request_id: Optional[str] = None,
    retry_after: Optional[float] = None,
    headers: Optional[Mapping[str, str]] = None,
) -> APIError:
    """Builds the error of a failed response.

    Reads `{"error": {"type", "code", "message", "param", "request_id"}}`, and also the older shapes
    (`error.details.code`, a bare `{"code", "field"}`, or `error` as a string).
    """
    record: Dict[str, Any] = body if isinstance(body, dict) else {}
    raw_error = record.get("error")
    err: Dict[str, Any] = raw_error if isinstance(raw_error, dict) else {}
    details = err.get("details")
    detail: Dict[str, Any] = details if isinstance(details, dict) else {}
    error_code = _text(err.get("code")) or _text(detail.get("code")) or _text(record.get("code"))
    param = _text(err.get("param")) or _text(detail.get("field")) or _text(record.get("field"))
    message = (
        _text(err.get("message"))
        or _text(record.get("message"))
        or _text(record.get("error"))
        or (_text(body) if not isinstance(body, dict) else None)
        or error_code
        or f"Request failed with status {status}"
    )
    cls = _class_for(status)
    return cls(
        message,
        status=status,
        type=_text(err.get("type")),
        error_code=error_code,
        param=param,
        details=details,
        body=body,
        request_id=_text(err.get("request_id")) or request_id,
        retry_after=retry_after,
        headers=headers,
    )


def _class_for(status: int) -> type[APIError]:
{% for e in error_classes %}
    if {{ e.test }}:
        return {{ e.name }}
{% endfor %}
    return APIError


class ErrorKind:
    """Stable categories of the errors the SDK raises, from `classify_error`."""

    #: Arguments rejected on the client before any request was sent.
    VALIDATION = "validation"
    #: The API rejected the request as malformed or semantically invalid (400, 422 and other unlisted 4xx).
    INVALID_REQUEST = "invalid_request"
    #: Missing, invalid or expired API key (401).
    AUTHENTICATION = "authentication"
    #: The key is valid but not allowed to do this (403).
    PERMISSION = "permission"
    NOT_FOUND = "not_found"
    #: The resource state forbids the operation (409).
    CONFLICT = "conflict"
    RATE_LIMITED = "rate_limited"
    #: The API failed (5xx).
    SERVER = "server"
    #: No usable response: DNS, socket, TLS or a body that is not JSON.
    NETWORK = "network"
    TIMEOUT = "timeout"
    #: A request with the same idempotency key is still running. Repeat the call with that key only.
    OUTCOME_UNKNOWN = "outcome_unknown"
    WEBHOOK_SIGNATURE = "webhook_signature"
    UNKNOWN = "unknown"


_RETRYABLE_STATUS = frozenset([{{ http.retry_statuses | join(", ") }}])


def _kind_of_status(status: int) -> str:
    if status == 401:
        return ErrorKind.AUTHENTICATION
    if status == 403:
        return ErrorKind.PERMISSION
    if status == 404:
        return ErrorKind.NOT_FOUND
    if status == 409:
        return ErrorKind.CONFLICT
    if status == 429:
        return ErrorKind.RATE_LIMITED
    if status >= 500:
        return ErrorKind.SERVER
    if status >= 400:
        return ErrorKind.INVALID_REQUEST
    return ErrorKind.UNKNOWN


def classify_error(error: BaseException) -> Tuple[str, bool]:
    """The `ErrorKind` of anything the SDK raised, and whether repeating the same call can succeed. Never raises."""
    if isinstance(error, APIError):
        return _kind_of_status(error.status), error.status in _RETRYABLE_STATUS
    if isinstance(error, APITimeoutError):
        return ErrorKind.TIMEOUT, True
    if isinstance(error, APIConnectionError):
        return ErrorKind.NETWORK, True
    if isinstance(error, OutcomeUnknownError):
        return ErrorKind.OUTCOME_UNKNOWN, False
    if isinstance(error, ValidationError):
        return ErrorKind.VALIDATION, False
    if isinstance(error, WebhookSignatureError):
        return ErrorKind.WEBHOOK_SIGNATURE, False
    return ErrorKind.UNKNOWN, False


def is_retryable(error: BaseException) -> bool:
    """Whether repeating the same call can succeed without changing it."""
    return classify_error(error)[1]
