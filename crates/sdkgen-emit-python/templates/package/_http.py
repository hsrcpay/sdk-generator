{{ header }}
"""HTTP transport: headers, retries with backoff, idempotency keys, errors, raw responses and pages."""

from __future__ import annotations

import asyncio
import email.utils
import json
import random
import time
import uuid
from dataclasses import dataclass, field, replace
from typing import (
    Any,
    AsyncIterator,
    Awaitable,
    Callable,
    Dict,
    Generic,
    Iterator,
    List,
    Mapping,
    Optional,
    Sequence,
    Tuple,
    TypeVar,
)
from urllib.parse import quote

import httpx
from typing_extensions import Literal, TypedDict

from ._errors import APIConnectionError, APIError, APITimeoutError, OutcomeUnknownError, ValidationError, make_api_error
from ._validation import check, validate
from ._version import VERSION

T = TypeVar("T")

DEFAULT_BASE_URL = {{ project.base_url | tojson }}
#: Timeout of each attempt, in seconds. Calls that need longer have their own.
DEFAULT_TIMEOUT = {{ timeout_s }}
DEFAULT_MAX_RETRIES = {{ http.max_retries }}
#: Base delay of the exponential backoff, in seconds.
DEFAULT_RETRY_DELAY = {{ retry_delay_s }}
{% if api_version.header %}
#: The API version this SDK is built for, sent as `{{ api_version.header }}`.
API_VERSION = {{ api_version.value | tojson }}
{% endif %}
USER_AGENT = f"{{ user_agent }}/{VERSION}"

_RETRYABLE_STATUS = frozenset([{{ http.retry_statuses | join(", ") }}])
#: `error.code` of the 409 that says a request with the same idempotency key is still running.
_KEY_IN_USE = {{ idempotency.in_use_code | tojson }}
#: Repeating these never changes the outcome beyond the first success (RFC 9110).
_SAFE_TO_REPEAT = frozenset(["GET", "PUT", "DELETE"])
_MAX_BACKOFF = {{ max_backoff_s }}
{% if idempotency.auto %}
#: Methods that get an automatic idempotency key.
_AUTO_IDEMPOTENT = frozenset([{% for m in idempotency.methods %}{{ m | upper | tojson }}, {% endfor %}])
{% endif %}


class NotGiven:
    """Marks an argument that was not given, as opposed to an explicit `None` (sent as JSON `null`)."""

    _instance: Optional["NotGiven"] = None

    def __new__(cls) -> "NotGiven":
        if cls._instance is None:
            cls._instance = super().__new__(cls)
        return cls._instance

    def __bool__(self) -> Literal[False]:
        return False

    def __repr__(self) -> str:
        return "NOT_GIVEN"


NOT_GIVEN = NotGiven()


class RequestOptions(TypedDict, total=False):
    """Per-call overrides accepted by every method."""

    #: Timeout of each attempt, in seconds.
    timeout: float
    #: Retry budget for this call; defaults to the client setting.
    max_retries: int
    #: Extra headers for this call.
    headers: Mapping[str, str]
{% if idempotency.auto %}
    #: Sent as `{{ http.idempotency_header }}`. The SDK creates one for every {{ idempotency.methods | join("/") }} call when you give
    #: none, and reuses it on retries, so a retried call is applied once.
{% else %}
    #: Sent as `{{ http.idempotency_header }}`. Only calls the API marks idempotent are retried with it.
{% endif %}
    idempotency_key: str


def new_idempotency_key() -> str:
    """A new idempotency key: `{{ idempotency.key_prefix }}` + a random UUID."""
    return f"{{ idempotency.key_prefix }}{uuid.uuid4()}"


Kind = Literal["data", "page", "void", "raw"]


@dataclass(frozen=True)
class Request:
    """One API call, before it is sent."""

    method: str
    path: str
    query: Dict[str, Any] = field(default_factory=dict)
    body: Any = NOT_GIVEN
    #: The API honors `{{ http.idempotency_header }}` here, so the call is retried with the same key.
    idempotent: bool = False
    #: `False` turns retries off for this endpoint.
    retry: bool = True
    kind: Kind = "data"
    #: Timeout of an endpoint that needs another one than the SDK default. A timeout set by the caller wins.
    timeout: Optional[float] = None


def path_param(value: str, name: str) -> str:
    """A path segment: checked to be a non-empty string, then percent-encoded."""
    if not isinstance(value, str) or value.strip() == "":
        raise ValidationError(f"{name} argument", [f"{name} must be a non-empty string"])
    return quote(value, safe="")


def prepare(
    method: str,
    path: str,
    params: Mapping[str, Any],
    *,
    model: Optional[str] = None,
    label: str = "",
    query: Sequence[str] = (),
    body_wrapper: Optional[str] = None,
    empty_body: bool = False,
    body: Any = NOT_GIVEN,
    body_type: Optional[List[Any]] = None,
    idempotent: bool = False,
    retry: bool = True,
    kind: Kind = "data",
    timeout: Optional[float] = None,
) -> Request:
    """Validates the arguments of a call and splits them into query and body."""
    given = {k: v for k, v in params.items() if v is not NOT_GIVEN}
    if model is not None:
        validate(model, given, label)
    if body_type is not None:
        check(body_type, body, label)
    query_part = {k: v for k, v in given.items() if k in query}
    body_part = {k: v for k, v in given.items() if k not in query}
    payload: Any = body
    if body is NOT_GIVEN:
        if body_part or empty_body:
            payload = {body_wrapper: body_part} if body_wrapper else body_part
    return Request(method, path, query_part, payload, idempotent, retry, kind, timeout)


@dataclass
class APIResponse(Generic[T]):
    """The data of a call together with its HTTP exchange, from `.with_raw_response`."""

    data: T
    status_code: int
    headers: httpx.Headers
    #: The `{{ http.request_id_header }}` response header.
    request_id: Optional[str]
    http_response: httpx.Response


def _query_value(value: Any) -> Optional[str]:
    if isinstance(value, bool):
        return "true" if value else "false"
    if value is None:
        return None
    return str(value)


def _encode_query(query: Mapping[str, Any]) -> List[Tuple[str, str]]:
    # Only absent values are left out: `false` is a filter of its own.
    pairs: List[Tuple[str, str]] = []
    for key, value in query.items():
        values = value if isinstance(value, (list, tuple)) else [value]
        for entry in values:
            text = _query_value(entry)
            if text is not None:
                pairs.append((key, text))
    return pairs


def _retry_after(response: httpx.Response) -> Optional[float]:
    """`Retry-After` in seconds (delta-seconds or HTTP date)."""
    raw = response.headers.get("retry-after")
    if raw is None or raw.strip() == "":
        return None
    try:
        seconds = float(raw)
        return seconds if seconds >= 0 else None
    except ValueError:
        pass
    try:
        date = email.utils.parsedate_to_datetime(raw)
    except (TypeError, ValueError):
        return None
    return max(0.0, date.timestamp() - time.time())


class _Transport:
    """Settings and the parts of a call that do not depend on sync or async I/O."""

    def __init__(
        self,
        api_key: str,
        *,
        base_url: Optional[str],
        timeout: Optional[float],
        max_retries: Optional[int],
        retry_delay: Optional[float],
{% if api_version.header %}
        api_version: Optional[str],
{% endif %}
        default_headers: Optional[Mapping[str, str]],
    ) -> None:
        max_retries = DEFAULT_MAX_RETRIES if max_retries is None else max_retries
        if timeout is not None and timeout <= 0:
            raise ValidationError("client arguments", ["timeout must be greater than zero"])
        if not isinstance(max_retries, int) or isinstance(max_retries, bool) or max_retries < 0:
            raise ValidationError("client arguments", ["max_retries must be a non-negative integer"])
        self.api_key = api_key
        self.base_url = (base_url or DEFAULT_BASE_URL).rstrip("/")
        self.timeout = None if timeout is None else float(timeout)
        self.max_retries = max_retries
        self.retry_delay = DEFAULT_RETRY_DELAY if retry_delay is None else retry_delay
{% if api_version.header %}
        self.api_version = api_version or API_VERSION
{% endif %}
        self.default_headers = dict(default_headers or {})

    def headers(self, request: Request, key: Optional[str], options: RequestOptions) -> Dict[str, str]:
        headers = {
            **self.default_headers,
            {{ auth.header | tojson }}: f"{{ auth_prefix }}{self.api_key}",
            "Accept": "application/json",
            "User-Agent": USER_AGENT,
{% if api_version.header %}
            {{ api_version.header | tojson }}: self.api_version,
{% endif %}
            **dict(options.get("headers") or {}),
        }
        if request.body is not NOT_GIVEN:
            headers["Content-Type"] = "application/json"
        if key:
            headers[{{ http.idempotency_header | tojson }}] = key
        return headers

    def idempotency_key(self, request: Request, options: RequestOptions) -> Optional[str]:
        given = options.get("idempotency_key")
        if given:
            return given
{% if idempotency.auto %}
        if request.idempotent and request.method in _AUTO_IDEMPOTENT:
            return new_idempotency_key()
{% endif %}
        return None

    def retries(self, request: Request, key: Optional[str], options: RequestOptions) -> int:
        if not request.retry:
            return 0
        if request.method not in _SAFE_TO_REPEAT and not (request.idempotent and key):
            return 0
        return options.get("max_retries", self.max_retries)

    def backoff(self, attempt: int, retry_after: Optional[float]) -> float:
        if retry_after is not None:
            return retry_after
        delay = self.retry_delay * (2.0**attempt) + random.random() * self.retry_delay
        return min(delay, _MAX_BACKOFF)

    def timeout_for(self, request: Request, options: RequestOptions) -> float:
        if "timeout" in options:
            return options["timeout"]
        if self.timeout is not None:
            return self.timeout
        return DEFAULT_TIMEOUT if request.timeout is None else request.timeout

    def outcome_unknown(self, response: httpx.Response, key: Optional[str]) -> Optional[OutcomeUnknownError]:
        """The error to raise when a request with this call's idempotency key is still running, else `None`."""
        if key is None or response.status_code != 409:
            return None
        try:
            self.parse(response)
        except APIError as error:
            if error.error_code == _KEY_IN_USE:
                return OutcomeUnknownError(key, error)
        return None

    def should_retry(self, response: httpx.Response, attempt: int, retries: int, key_in_use: bool) -> Optional[float]:
        """The wait before the next attempt, or `None` when the response is final."""
        if not (key_in_use or response.status_code in _RETRYABLE_STATUS) or attempt >= retries:
            return None
        retry_after = _retry_after(response)
        # A wait longer than the backoff cap (planned maintenance) is reported instead of slept through.
        if retry_after is not None and retry_after > _MAX_BACKOFF:
            return None
        return self.backoff(attempt, retry_after)

    def build(self, request: Request, key: Optional[str], options: RequestOptions) -> Dict[str, Any]:
        content = None if request.body is NOT_GIVEN else json.dumps(request.body).encode()
        return {
            "method": request.method,
            "url": f"{self.base_url}{request.path}",
            "params": _encode_query(request.query),
            "headers": self.headers(request, key, options),
            "content": content,
            "timeout": self.timeout_for(request, options),
        }

    def parse(self, response: httpx.Response) -> Tuple[Any, Optional[str]]:
        """The decoded body and the request id; raises the typed error of a failed response."""
        request_id = response.headers.get({{ http.request_id_header | tojson }})
        text = response.text
        try:
            body = json.loads(text) if text else None
        except ValueError:
            if not response.is_success:
                raise make_api_error(
                    response.status_code,
                    text[:200] or response.reason_phrase,
                    request_id,
                    _retry_after(response),
                    response.headers,
                ) from None
            raise APIConnectionError("Response body is not valid JSON") from None
        if not response.is_success:
            raise make_api_error(response.status_code, body, request_id, _retry_after(response), response.headers)
        return body, request_id

    @staticmethod
    def data(body: Any) -> Any:
{% if data_field %}
        return body.get({{ data_field | tojson }}) if isinstance(body, dict) else None
{% else %}
        return body
{% endif %}

    @staticmethod
    def connection_error(error: httpx.HTTPError, timeout: float, key: Optional[str]) -> APIConnectionError:
        if isinstance(error, httpx.TimeoutException):
            return APITimeoutError(timeout, key)
        return APIConnectionError(str(error) or type(error).__name__, key)


class _PageBase(Generic[T]):
    """Envelope of a paginated list: the items in `data`{% for f in page_fields %}, `{{ f }}`{% endfor %}."""

{% for f in page_fields %}
    {{ f }}: int
{% endfor %}

    def __init__(self, body: Any, request: Request) -> None:
        record = body if isinstance(body, dict) else {}
        items = record.get({{ page_items | tojson }})
        self.data: List[T] = list(items) if isinstance(items, list) else []
{% for f in page_fields %}
        self.{{ f }} = int(record.get({{ f | tojson }}) or 0)
{% endfor %}
        self._request = request

    def has_next_page(self) -> bool:
        """Whether a page follows this one."""
        return len(self.data) > 0 and self.page < self.pages

    def _next_request(self) -> Request:
        return replace(self._request, query={**self._request.query, "page": self.page + 1})

    def __repr__(self) -> str:
        return f"{type(self).__name__}(data=<{len(self.data)} items>, page={self.page}, pages={self.pages})"


class SyncPage(_PageBase[T]):
    """One page of a list. Iterate it to walk every item of every page."""

    def __init__(self, body: Any, request: Request, fetch: Callable[[Request], "SyncPage[T]"]) -> None:
        super().__init__(body, request)
        self._fetch = fetch

    def iter_pages(self) -> Iterator["SyncPage[T]"]:
        """This page and every page after it."""
        page: SyncPage[T] = self
        while True:
            yield page
            if not page.has_next_page():
                return
            page = page._fetch(page._next_request())

    def auto_paging_iter(self) -> Iterator[T]:
        """Every item of this page and of every page after it, fetched as needed."""
        for page in self.iter_pages():
            yield from page.data

    def __iter__(self) -> Iterator[T]:
        return self.auto_paging_iter()


class AsyncPage(_PageBase[T]):
    """One page of a list. Iterate it with `async for` to walk every item of every page."""

    def __init__(self, body: Any, request: Request, fetch: Callable[[Request], Awaitable["AsyncPage[T]"]]) -> None:
        super().__init__(body, request)
        self._fetch = fetch

    async def iter_pages(self) -> AsyncIterator["AsyncPage[T]"]:
        """This page and every page after it."""
        page: AsyncPage[T] = self
        while True:
            yield page
            if not page.has_next_page():
                return
            page = await page._fetch(page._next_request())

    async def auto_paging_iter(self) -> AsyncIterator[T]:
        """Every item of this page and of every page after it, fetched as needed."""
        async for page in self.iter_pages():
            for item in page.data:
                yield item

    def __aiter__(self) -> AsyncIterator[T]:
        return self.auto_paging_iter()


class SyncHttpClient(_Transport):
    """Sends requests with a blocking `httpx.Client`."""

    def __init__(self, api_key: str, *, http_client: Optional[httpx.Client] = None, **settings: Any) -> None:
        super().__init__(api_key, **settings)
        self._owned = http_client is None
        self._client = http_client or httpx.Client()

    def close(self) -> None:
        if self._owned:
            self._client.close()

    def send(self, request: Request, options: Optional[RequestOptions] = None) -> httpx.Response:
        opts: RequestOptions = options or {}
        # One key for every attempt, so a retried call is applied once.
        key = self.idempotency_key(request, opts)
        retries = self.retries(request, key, opts)
        args = self.build(request, key, opts)
        attempt = 0
        while True:
            try:
                response = self._client.request(**args)
            except httpx.HTTPError as error:
                if attempt >= retries:
                    raise self.connection_error(error, args["timeout"], key) from error
                time.sleep(self.backoff(attempt, None))
                attempt += 1
                continue
            unknown = self.outcome_unknown(response, key)
            wait = self.should_retry(response, attempt, retries, unknown is not None)
            if wait is None:
                if unknown is not None:
                    raise unknown from unknown.api_error
                return response
            time.sleep(wait)
            attempt += 1

    def call(self, request: Request, options: Optional[RequestOptions] = None) -> Any:
        """The result of a call: its data, a page, the whole body or `None`."""
        return self.call_raw(request, options).data

    def call_raw(self, request: Request, options: Optional[RequestOptions] = None) -> APIResponse[Any]:
        """The result of a call together with its HTTP exchange."""
        response = self.send(request, options)
        body, request_id = self.parse(response)
        data: Any
        if request.kind == "page":
            data = SyncPage(body, request, lambda next_request: self.call(next_request, options))
        elif request.kind == "data":
            data = self.data(body)
        elif request.kind == "raw":
            data = body
        else:
            data = None
        return APIResponse(data, response.status_code, response.headers, request_id, response)


class AsyncHttpClient(_Transport):
    """Sends requests with an `httpx.AsyncClient`."""

    def __init__(self, api_key: str, *, http_client: Optional[httpx.AsyncClient] = None, **settings: Any) -> None:
        super().__init__(api_key, **settings)
        self._owned = http_client is None
        self._client = http_client or httpx.AsyncClient()

    async def close(self) -> None:
        if self._owned:
            await self._client.aclose()

    async def send(self, request: Request, options: Optional[RequestOptions] = None) -> httpx.Response:
        opts: RequestOptions = options or {}
        key = self.idempotency_key(request, opts)
        retries = self.retries(request, key, opts)
        args = self.build(request, key, opts)
        attempt = 0
        while True:
            try:
                response = await self._client.request(**args)
            except httpx.HTTPError as error:
                if attempt >= retries:
                    raise self.connection_error(error, args["timeout"], key) from error
                await asyncio.sleep(self.backoff(attempt, None))
                attempt += 1
                continue
            unknown = self.outcome_unknown(response, key)
            wait = self.should_retry(response, attempt, retries, unknown is not None)
            if wait is None:
                if unknown is not None:
                    raise unknown from unknown.api_error
                return response
            await asyncio.sleep(wait)
            attempt += 1

    async def call(self, request: Request, options: Optional[RequestOptions] = None) -> Any:
        """The result of a call: its data, a page, the whole body or `None`."""
        return (await self.call_raw(request, options)).data

    async def call_raw(self, request: Request, options: Optional[RequestOptions] = None) -> APIResponse[Any]:
        """The result of a call together with its HTTP exchange."""
        response = await self.send(request, options)
        body, request_id = self.parse(response)
        data: Any
        if request.kind == "page":
            data = AsyncPage(body, request, lambda next_request: self.call(next_request, options))
        elif request.kind == "data":
            data = self.data(body)
        elif request.kind == "raw":
            data = body
        else:
            data = None
        return APIResponse(data, response.status_code, response.headers, request_id, response)
