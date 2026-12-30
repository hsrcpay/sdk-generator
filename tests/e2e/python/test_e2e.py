"""End-to-end test of the generated Python SDK (./out) against the shared mock server (../mock/server.py).

tests/e2e/run.sh starts the server and sets ACME_MOCK_URL.
"""

from __future__ import annotations

import asyncio
import hashlib
import hmac
import json
import os
import time
from typing import Any, Callable, Dict, List, Optional, Tuple

import httpx
import pytest

import acme
from acme import webhooks

MOCK = os.environ.get("ACME_MOCK_URL", "http://127.0.0.1:4010")


def reply(status: int = 200, body: Any = None, headers: Optional[Dict[str, str]] = None, drop: bool = False) -> Dict[str, Any]:
    return {"status": status, "body": body, "headers": headers or {}, "drop": drop}


def key_in_use() -> Dict[str, Any]:
    return reply(409, {"error": {"type": "conflict", "code": "idempotency_key_in_use", "message": "still running"}})


def ok(data: Any, status: int = 200) -> Dict[str, Any]:
    return reply(status, {"data": data})


def charge(charge_id: str) -> Dict[str, Any]:
    return {"id": charge_id, "amount": 100, "currency": "USD", "status": "succeeded", "created_at": "2026-12-19T00:00:00Z"}


def queue(*replies: Dict[str, Any]) -> None:
    httpx.post(f"{MOCK}/__mock/replies", json=list(replies)).raise_for_status()


def seen() -> List[Dict[str, Any]]:
    return list(httpx.get(f"{MOCK}/__mock/seen").json())


def query(request: Dict[str, Any], name: str) -> List[str]:
    return [v for k, v in request["query"] if k == name]


@pytest.fixture(autouse=True)
def reset() -> None:
    httpx.post(f"{MOCK}/__mock/reset").raise_for_status()


def client(**settings: Any) -> acme.AcmeClient:
    return acme.AcmeClient("sk_test_123", base_url=MOCK, retry_delay=0.001, **settings)


def test_reads_the_key_from_the_environment(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("ACME_API_KEY", raising=False)
    with pytest.raises(acme.ValidationError, match="ACME_API_KEY"):
        acme.AcmeClient()
    monkeypatch.setenv("ACME_API_KEY", "sk_test_env")
    assert acme.AcmeClient().is_test_mode


def test_refuses_the_wrong_kind_of_key() -> None:
    with pytest.raises(acme.ValidationError, match="secret"):
        acme.AcmeClient("pk_test_1")
    with pytest.raises(acme.ValidationError, match="api_key"):
        acme.AcmeClient(" ")


def test_sends_auth_version_and_user_agent_and_encodes_path_params() -> None:
    queue(ok(charge("ch 1")))
    result = client().charges.retrieve("ch 1")
    assert result["id"] == "ch 1"
    request = seen()[0]
    assert request["method"] == "GET"
    assert request["path"] == "/v1/charges/ch%201"
    assert request["headers"]["authorization"] == "Bearer sk_test_123"
    assert request["headers"]["acme-version"] == acme.API_VERSION
    assert request["headers"]["user-agent"].startswith("acme-python/")


def test_splits_query_and_body_fields_and_sends_explicit_nulls() -> None:
    queue(ok(charge("ch_1"), 201))
    client().charges.create(account_id="acc_1", amount=500, currency="USD", description=None, capture=False)
    request = seen()[0]
    assert request["method"] == "POST"
    assert query(request, "account_id") == ["acc_1"]
    assert request["body"] == {"amount": 500, "currency": "USD", "description": None, "capture": False}


def test_sends_an_empty_object_when_no_body_field_is_given() -> None:
    queue(ok({"id": "re_1", "amount": 5}))
    client().charges.refunds.create("ch_1")
    assert seen()[0]["body"] == {}


def test_repeats_array_query_params_and_sends_false_flags() -> None:
    page = {"data": [], "total": 0, "page": 1, "limit": 10, "pages": 0}
    queue(reply(200, page), reply(200, page))
    client().charges.list(status=["succeeded", "failed"], include_deleted=False)
    client().charges.list(include_deleted=True, limit=10)
    first, second = seen()
    assert query(first, "status") == ["succeeded", "failed"]
    assert query(first, "include_deleted") == ["false"]
    assert query(first, "limit") == []
    assert query(second, "include_deleted") == ["true"]
    assert query(second, "limit") == ["10"]


def test_validates_arguments_before_sending() -> None:
    with pytest.raises(acme.ValidationError, match="amount"):
        client().charges.create(amount=0, currency="USD")
    with pytest.raises(acme.ValidationError, match="currency"):
        client().charges.create(amount=1, currency="XXX")  # type: ignore[arg-type]
    with pytest.raises(acme.ValidationError, match="charge_id"):
        client().charges.retrieve("")
    assert seen() == []


def test_refuses_text_that_breaks_a_pattern_without_showing_it() -> None:
    card = "4242424242424242"
    calls: List[Tuple[str, Callable[[], Any]]] = [
        ("bin", lambda: client().card_lookups.create(bin=card)),
        ("bin", lambda: client().card_lookups.create(bin="123456\n")),
        ("bin", lambda: client().card_lookups.create(bin="\u0661" * 6)),
        ("expiry.month", lambda: client().card_lookups.create(bin="424242", expiry={"month": card})),
        ("accepted shapes", lambda: client().payment_methods.create({"type": "card", "number": f"{card} x"})),
    ]
    for field, call in calls:
        with pytest.raises(acme.ValidationError) as caught:
            call()
        assert field in str(caught.value)
        assert card not in f"{caught.value} {caught.value!r}"
    assert seen() == []

    queue(ok({"brand": "visa"}))
    client().card_lookups.create(bin="42424242", expiry={"month": "12"})
    assert seen()[0]["body"] == {"bin": "42424242", "expiry": {"month": "12"}}


def test_sends_a_union_body_as_is() -> None:
    queue(ok({"id": "pm_1", "type": "card"}))
    method = client().payment_methods.create({"type": "card", "number": "4242"})
    assert method["id"] == "pm_1"
    assert seen()[0]["body"] == {"type": "card", "number": "4242"}


def test_creates_one_idempotency_key_and_reuses_it_on_retries() -> None:
    queue(reply(503, {}), reply(502, {}), ok(charge("ch_1")))
    client().charges.create(amount=1, currency="EUR")
    requests = seen()
    assert len(requests) == 3
    keys = {r["headers"]["idempotency-key"] for r in requests}
    assert len(keys) == 1
    assert keys.pop().startswith("acme_")


def test_sends_the_callers_idempotency_key() -> None:
    queue(ok(charge("ch_1")))
    client().charges.create(amount=1, currency="TRY", request_options={"idempotency_key": "order-42"})
    assert seen()[0]["headers"]["idempotency-key"] == "order-42"


def test_retries_a_key_that_is_still_in_use_with_the_same_key() -> None:
    queue(key_in_use(), ok(charge("ch_1")))
    assert client().charges.create(amount=1, currency="EUR")["id"] == "ch_1"
    first, second = seen()
    assert first["headers"]["idempotency-key"] == second["headers"]["idempotency-key"]


def test_reports_a_key_that_stays_in_use_as_an_unknown_outcome() -> None:
    async def run() -> None:
        async with acme.AsyncAcmeClient("sk_test_123", base_url=MOCK, max_retries=0) as async_client:
            await async_client.charges.create(amount=1, currency="EUR")

    queue(key_in_use(), key_in_use(), key_in_use(), key_in_use())
    with pytest.raises(acme.OutcomeUnknownError) as caught:
        client().charges.create(amount=1, currency="EUR")
    requests = seen()
    assert len(requests) == 3
    assert caught.value.idempotency_key == requests[0]["headers"]["idempotency-key"]
    assert not isinstance(caught.value, acme.APIError)
    assert caught.value.api_error.status == 409
    assert acme.classify_error(caught.value) == (acme.ErrorKind.OUTCOME_UNKNOWN, False)
    with pytest.raises(acme.OutcomeUnknownError):
        asyncio.run(run())


def test_uses_the_timeout_of_the_endpoint_unless_the_client_sets_one() -> None:
    slow = {**ok(charge("ch_1")), "delay": 1.5}
    queue(slow, slow)
    with pytest.raises(acme.APITimeoutError) as caught:
        client().charges.capture("ch_1")
    assert caught.value.idempotency_key == seen()[0]["headers"]["idempotency-key"]
    assert client(timeout=10).charges.capture("ch_1")["id"] == "ch_1"


def test_never_retries_an_operation_marked_not_retryable() -> None:
    queue(reply(503, {"error": {"type": "api_error", "code": "unavailable", "message": "down"}}), ok(charge("ch_1")))
    with pytest.raises(acme.InternalServerError) as caught:
        client().charges.capture("ch_1")
    assert caught.value.status == 503
    assert len(seen()) == 1


def test_honors_retry_after_and_max_retries() -> None:
    limited = reply(429, {}, {"retry-after": "0"})
    queue(limited, ok(charge("ch_1")), limited)
    acme_client = client()
    acme_client.charges.retrieve("ch_1")
    with pytest.raises(acme.RateLimitError) as caught:
        acme_client.charges.retrieve("ch_1", request_options={"max_retries": 0})
    assert caught.value.retry_after == 0
    assert acme.classify_error(caught.value) == (acme.ErrorKind.RATE_LIMITED, True)
    assert len(seen()) == 3


def test_retries_network_failures_then_reports_them() -> None:
    queue(reply(drop=True), ok(charge("ch_1")))
    assert client().charges.retrieve("ch_1")["id"] == "ch_1"
    queue(reply(drop=True), reply(drop=True))
    with pytest.raises(acme.APIConnectionError) as caught:
        client(max_retries=1).charges.retrieve("ch_1")
    assert acme.classify_error(caught.value) == (acme.ErrorKind.NETWORK, True)


def test_reads_typed_errors_from_the_error_envelope() -> None:
    body = {"error": {"type": "invalid_request", "code": "resource_missing", "message": "No such charge", "param": "id", "request_id": "req_body"}}
    queue(reply(404, body))
    with pytest.raises(acme.NotFoundError) as caught:
        client().charges.retrieve("ch_x")
    error = caught.value
    assert isinstance(error, acme.APIError)
    assert error.error_code == acme.ErrorCode.RESOURCE_MISSING
    assert error.type == "invalid_request"
    assert error.param == "id"
    assert error.request_id == "req_body"
    assert error.message == "No such charge"


def test_reads_the_legacy_error_envelope() -> None:
    queue(reply(409, {"success": False, "message": "Conflict", "error": {"code": 409, "message": "busy", "details": {"code": "in_use", "field": "x"}}}))
    with pytest.raises(acme.ConflictError) as caught:
        client().charges.retrieve("ch_1")
    assert caught.value.error_code == "in_use"
    assert caught.value.param == "x"
    assert caught.value.request_id == "req_1"


def test_paginates_through_every_page() -> None:
    def page(n: int, ids: List[str]) -> Dict[str, Any]:
        return reply(200, {"data": [charge(i) for i in ids], "total": 3, "page": n, "limit": 2, "pages": 2})

    queue(page(1, ["a", "b"]), page(2, ["c"]))
    ids = [c["id"] for c in client().charges.list(limit=2)]
    assert ids == ["a", "b", "c"]
    requests = seen()
    assert len(requests) == 2
    assert query(requests[1], "page") == ["2"]
    assert query(requests[1], "limit") == ["2"]


def test_returns_one_page_with_its_counters() -> None:
    queue(reply(200, {"data": [charge("a")], "total": 7, "page": 1, "limit": 1, "pages": 7}))
    page = client().charges.list()
    assert len(page.data) == 1
    assert (page.total, page.pages) == (7, 7)
    assert page.has_next_page()


def test_returns_the_http_exchange_with_the_result() -> None:
    queue(ok(charge("ch_1")))
    response = client().charges.with_raw_response.retrieve("ch_1")
    assert response.status_code == 200
    assert response.request_id == "req_1"
    assert response.data["id"] == "ch_1"


def test_deletes_with_an_empty_response() -> None:
    queue(reply(204))
    assert client().charges.delete("ch_1") is None  # type: ignore[func-returns-value]
    assert seen()[0]["method"] == "DELETE"


def test_async_client_sends_and_paginates() -> None:
    async def run() -> List[str]:
        async with acme.AsyncAcmeClient("sk_test_123", base_url=MOCK, retry_delay=0.001) as async_client:
            first = await async_client.charges.retrieve("ch_1")
            assert first["id"] == "ch_1"
            page = await async_client.charges.list(limit=1)
            return [c["id"] async for c in page]

    queue(
        reply(503, {}),
        ok(charge("ch_1")),
        reply(200, {"data": [charge("a")], "total": 2, "page": 1, "limit": 1, "pages": 2}),
        reply(200, {"data": [charge("b")], "total": 2, "page": 2, "limit": 1, "pages": 2}),
    )
    assert asyncio.run(run()) == ["a", "b"]
    assert len(seen()) == 4


BODY = json.dumps({"id": "evt_1", "type": "charge.succeeded", "data": {"id": "ch_1"}}).encode()


def sign(secret: str, payload: bytes) -> str:
    return hmac.new(secret.encode(), payload, hashlib.sha256).hexdigest()


def timestamped(secret: str, t: int) -> str:
    return f"t={t},v1={sign(secret, f'{t}.'.encode() + BODY)}"


def test_webhooks_accept_a_timestamped_signature_and_parse_the_event() -> None:
    event = webhooks.construct_event(BODY, timestamped("whsec_1", int(time.time())), "whsec_1")
    assert event["id"] == "evt_1"
    assert event["data"]["id"] == "ch_1"


def test_webhooks_read_headers_and_accept_any_secret_during_rotation() -> None:
    headers = {"Acme-Signature": timestamped("whsec_new", int(time.time()))}
    webhooks.verify_signature(BODY, headers, ["whsec_old", "whsec_new"])


def test_webhooks_reject_stale_tampered_and_missing_signatures() -> None:
    now = int(time.time())
    checks = [
        (BODY, timestamped("whsec_1", now - 3600), "whsec_1", "tolerance"),
        (b"{}", timestamped("whsec_1", now), "whsec_1", "does not match"),
        (BODY, None, "whsec_1", "Missing"),
        (BODY, timestamped("whsec_1", now), "wrong", "does not match"),
    ]
    for payload, header, secret, message in checks:
        with pytest.raises(acme.WebhookSignatureError, match=message):
            webhooks.verify_signature(payload, header, secret)


def test_webhooks_accept_the_legacy_hex_signature() -> None:
    webhooks.verify_signature(BODY, f"sha256={sign('whsec_1', BODY)}", "whsec_1")
