<?php

// End-to-end test of the generated PHP SDK (../out) against the shared mock server (../../mock/server.py).
// tests/e2e/run.sh starts the server and sets ACME_MOCK_URL.

declare(strict_types=1);

namespace Acme\E2E;

use Acme\AcmeClient;
use Acme\Enum\ChargeStatus;
use Acme\Enum\Currency;
use Acme\ErrorCode;
use Acme\ErrorKind;
use Acme\Exception\ApiException;
use Acme\Exception\ConflictException;
use Acme\Exception\ConnectionException;
use Acme\Exception\InternalServerException;
use Acme\Exception\NotFoundException;
use Acme\Exception\OutcomeUnknownException;
use Acme\Exception\RateLimitException;
use Acme\Exception\TimeoutException;
use Acme\Exception\ValidationException;
use Acme\Exception\WebhookSignatureException;
use Acme\KeyKind;
use Acme\RequestOptions;
use Acme\Webhook;
use PHPUnit\Framework\TestCase;

final class E2ETest extends TestCase
{
    private const EVENT = '{"id":"evt_1","type":"charge.succeeded","data":{"id":"ch_1"}}';

    private static function mock(): string
    {
        $url = getenv('ACME_MOCK_URL');
        return is_string($url) && $url !== '' ? $url : 'http://127.0.0.1:4010';
    }

    private static function call(string $method, string $path, mixed $body = null): mixed
    {
        $context = stream_context_create(['http' => [
            'method' => $method,
            'header' => "Content-Type: application/json\r\n",
            'content' => $body === null ? '' : json_encode($body, JSON_THROW_ON_ERROR),
        ]]);
        $text = file_get_contents(self::mock() . $path, false, $context);
        self::assertIsString($text);
        return $text === '' ? null : json_decode($text, true, 512, JSON_THROW_ON_ERROR);
    }

    /**
     * @param array<string, string> $headers
     * @return array<string, mixed>
     */
    private static function reply(int $status = 200, mixed $body = null, array $headers = [], bool $drop = false): array
    {
        return ['status' => $status, 'body' => $body, 'headers' => (object) $headers, 'drop' => $drop];
    }

    /** @return array<string, mixed> */
    private static function ok(mixed $data): array
    {
        return self::reply(200, ['data' => $data]);
    }

    /** @return array<string, mixed> */
    private static function keyInUse(): array
    {
        return self::reply(409, ['error' => ['type' => 'conflict', 'code' => 'idempotency_key_in_use', 'message' => 'still running']]);
    }

    /** @return array<string, mixed> */
    private static function charge(string $id): array
    {
        return ['id' => $id, 'amount' => 100, 'currency' => 'USD', 'status' => 'succeeded', 'created_at' => '2026-12-19T00:00:00Z'];
    }

    /** @param array<string, mixed> ...$replies */
    private static function queue(array ...$replies): void
    {
        self::call('POST', '/__mock/replies', $replies);
    }

    /** @return list<array{method: string, path: string, query: list<array{string, string}>, headers: array<string, string>, body: mixed}> */
    private static function seen(): array
    {
        /** @var list<array{method: string, path: string, query: list<array{string, string}>, headers: array<string, string>, body: mixed}> $seen */
        $seen = self::call('GET', '/__mock/seen');
        return $seen;
    }

    /**
     * @param array{query: list<array{string, string}>} $request
     * @return list<string>
     */
    private static function query(array $request, string $name): array
    {
        return array_values(array_map(fn (array $kv): string => $kv[1], array_filter($request['query'], fn (array $kv): bool => $kv[0] === $name)));
    }

    protected function setUp(): void
    {
        self::call('POST', '/__mock/reset');
    }

    /** @param array<string, mixed> $options */
    private static function client(array $options = []): AcmeClient
    {
        /** @var array{max_retries?: int} $options */
        return new AcmeClient('sk_test_123', ['base_url' => self::mock(), 'retry_delay' => 0.001, ...$options]);
    }

    public function testReadsTheKeyFromTheEnvironment(): void
    {
        putenv('ACME_API_KEY=sk_test_env');
        try {
            $client = new AcmeClient(null, ['base_url' => self::mock()]);
        } finally {
            putenv('ACME_API_KEY');
        }
        self::assertTrue($client->isTestMode());
        self::queue(self::ok(self::charge('ch_1')));
        $client->charges->retrieve('ch_1');
        self::assertSame('Bearer sk_test_env', self::seen()[0]['headers']['authorization']);
    }

    public function testRefusesTheWrongKindOfKey(): void
    {
        try {
            new AcmeClient('pk_test_123');
            self::fail('no exception');
        } catch (ValidationException $error) {
            self::assertStringContainsString('secret key', $error->getMessage());
        }
        self::assertSame(KeyKind::PUBLISHABLE, KeyKind::detect('pk_live_1'));
    }

    public function testSendsAuthVersionAndUserAgentAndEncodesPathParams(): void
    {
        self::queue(self::ok(['id' => 're_1', 'amount' => 5]));
        $refund = self::client()->charges->refunds->retrieve('ch 1/x', 're_1');
        self::assertSame(5, $refund['amount']);
        $request = self::seen()[0];
        self::assertSame('/v1/charges/ch%201%2Fx/refunds/re_1', $request['path']);
        self::assertSame('Bearer sk_test_123', $request['headers']['authorization']);
        self::assertSame('2026-12-19', $request['headers']['acme-version']);
        self::assertStringStartsWith('acme-php/', $request['headers']['user-agent']);
    }

    public function testSplitsQueryAndBodyFieldsAndSendsExplicitNulls(): void
    {
        self::queue(self::ok(self::charge('ch_1')));
        $charge = self::client()->charges->create(['account_id' => 'acct_1', 'amount' => 100, 'currency' => Currency::USD, 'description' => null]);
        self::assertSame('ch_1', $charge['id']);
        self::assertSame(ChargeStatus::SUCCEEDED, $charge['status']);
        $request = self::seen()[0];
        self::assertSame(['acct_1'], self::query($request, 'account_id'));
        self::assertSame(['amount' => 100, 'currency' => 'USD', 'description' => null], $request['body']);
    }

    public function testSendsEmptyObjectsAsObjects(): void
    {
        self::queue(self::ok(self::charge('ch_1')), self::ok(['id' => 're_1', 'amount' => 5]));
        $client = self::client();
        $client->charges->create(['amount' => 100, 'currency' => Currency::USD, 'metadata' => []]);
        $client->charges->refunds->create('ch_1');
        $seen = json_decode((string) file_get_contents(self::mock() . '/__mock/seen'));
        self::assertIsArray($seen);
        self::assertIsObject($seen[0]);
        self::assertIsObject($seen[1]);
        self::assertSame('{"amount":100,"currency":"USD","metadata":{}}', json_encode($seen[0]->body ?? null));
        self::assertSame('{}', json_encode($seen[1]->body ?? null));
    }

    public function testAccessTokenClientSendsTheToken(): void
    {
        self::queue(self::ok(self::charge('ch_1')));
        AcmeClient::withAccessToken(' eyJhbGciOi.e30.c2ln ', ['base_url' => self::mock()])->charges->retrieve('ch_1');
        self::assertSame('Bearer eyJhbGciOi.e30.c2ln', self::seen()[0]['headers']['authorization']);
        foreach (['' => 'accessToken is required', 'sk_test_123' => 'accessToken is an API key'] as $token => $message) {
            try {
                AcmeClient::withAccessToken($token);
                self::fail('Expected ValidationException');
            } catch (ValidationException $error) {
                self::assertStringContainsString($message, $error->getMessage());
            }
        }
    }

    public function testRepeatsArrayQueryParamsAndSendsFalseFlags(): void
    {
        $page = self::reply(200, ['data' => [], 'total' => 0, 'page' => 1, 'limit' => 10, 'pages' => 0]);
        self::queue($page, $page);
        $client = self::client();
        $client->charges->list(['status' => [ChargeStatus::SUCCEEDED, ChargeStatus::FAILED], 'include_deleted' => false]);
        $client->charges->list(['limit' => 10, 'include_deleted' => true]);
        [$first, $second] = self::seen();
        self::assertSame(['succeeded', 'failed'], self::query($first, 'status'));
        self::assertSame(['false'], self::query($first, 'include_deleted'));
        self::assertSame([], self::query($first, 'limit'));
        self::assertSame(['true'], self::query($second, 'include_deleted'));
        self::assertSame(['10'], self::query($second, 'limit'));
    }

    public function testValidatesArgumentsBeforeSending(): void
    {
        $client = self::client();
        $calls = [
            'amount' => fn () => $client->charges->create(['amount' => 0, 'currency' => 'USD']),
            'currency' => fn () => $client->charges->create(['amount' => 1, 'currency' => 'XXX']), // @phpstan-ignore argument.type
            'chargeId' => fn () => $client->charges->retrieve(''),
            'unknown field' => fn () => $client->charges->list(['nope' => 1]),
        ];
        foreach ($calls as $field => $call) {
            try {
                $call();
                self::fail("no exception for {$field}");
            } catch (ValidationException $error) {
                self::assertStringContainsString($field, $error->getMessage());
                self::assertSame(ErrorKind::VALIDATION, ErrorKind::of($error));
            }
        }
        self::assertSame([], self::seen());
    }

    public function testRefusesTextThatBreaksAPatternWithoutShowingIt(): void
    {
        $client = self::client();
        $card = '4242424242424242';
        $calls = [
            ['bin', fn () => $client->cardLookups->create(['bin' => $card])],
            ['bin', fn () => $client->cardLookups->create(['bin' => "123456\n"])],
            ['bin', fn () => $client->cardLookups->create(['bin' => "\xff"])],
            ['expiry.month', fn () => $client->cardLookups->create(['bin' => '424242', 'expiry' => ['month' => $card]])],
            ['accepted shapes', fn () => $client->paymentMethods->create(['type' => 'card', 'number' => "{$card} x"])],
        ];
        foreach ($calls as [$field, $call]) {
            try {
                $call();
                self::fail("no exception for {$field}");
            } catch (ValidationException $error) {
                self::assertStringContainsString($field, $error->getMessage());
                self::assertStringNotContainsString($card, $error->getMessage());
            }
        }
        self::assertSame([], self::seen());

        self::queue(self::ok(['brand' => 'visa']));
        $client->cardLookups->create(['bin' => '42424242', 'expiry' => ['month' => '12']]);
        self::assertSame(['bin' => '42424242', 'expiry' => ['month' => '12']], self::seen()[0]['body']);
    }

    public function testSendsAUnionBodyAsIs(): void
    {
        self::queue(self::ok(['id' => 'pm_1', 'type' => 'card']));
        $method = self::client()->paymentMethods->create(['type' => 'card', 'number' => '4242']);
        self::assertSame('pm_1', $method['id']);
        self::assertSame(['type' => 'card', 'number' => '4242'], self::seen()[0]['body']);
    }

    public function testCreatesOneIdempotencyKeyAndReusesItOnRetries(): void
    {
        self::queue(self::reply(503, []), self::reply(502, []), self::ok(self::charge('ch_1')));
        self::client()->charges->create(['amount' => 1, 'currency' => Currency::EUR]);
        $requests = self::seen();
        self::assertCount(3, $requests);
        $keys = array_unique(array_map(fn (array $r): string => $r['headers']['idempotency-key'], $requests));
        self::assertCount(1, $keys);
        self::assertStringStartsWith('acme_', $keys[0]);
    }

    public function testSendsTheCallersIdempotencyKey(): void
    {
        self::queue(self::ok(self::charge('ch_1')));
        self::client()->charges->create(['amount' => 1, 'currency' => Currency::TRY], new RequestOptions(idempotencyKey: 'order-42'));
        self::assertSame('order-42', self::seen()[0]['headers']['idempotency-key']);
    }

    public function testRetriesAKeyThatIsStillInUseWithTheSameKey(): void
    {
        self::queue(self::keyInUse(), self::ok(self::charge('ch_1')));
        self::client()->charges->create(['amount' => 1, 'currency' => Currency::EUR]);
        $requests = self::seen();
        self::assertCount(2, $requests);
        self::assertSame($requests[0]['headers']['idempotency-key'], $requests[1]['headers']['idempotency-key']);
    }

    public function testReportsAKeyThatStaysInUseAsAnUnknownOutcome(): void
    {
        self::queue(self::keyInUse(), self::keyInUse(), self::keyInUse());
        try {
            self::client()->charges->create(['amount' => 1, 'currency' => Currency::EUR]);
            self::fail('no exception');
        } catch (OutcomeUnknownException $error) {
            $requests = self::seen();
            self::assertCount(3, $requests);
            self::assertSame($requests[0]['headers']['idempotency-key'], $error->idempotencyKey);
            self::assertSame(409, $error->apiError->status);
            self::assertSame(ErrorKind::OUTCOME_UNKNOWN, ErrorKind::of($error));
            self::assertFalse(ErrorKind::isRetryable($error));
        }
    }

    public function testUsesTheTimeoutOfTheEndpointUnlessTheClientSetsOne(): void
    {
        $slow = [...self::ok(self::charge('ch_1')), 'delay' => 1.5];
        self::queue($slow, $slow);
        try {
            self::client()->charges->capture('ch_1');
            self::fail('no exception');
        } catch (TimeoutException $error) {
            self::assertSame(ErrorKind::TIMEOUT, ErrorKind::of($error));
            self::assertSame(self::seen()[0]['headers']['idempotency-key'], $error->idempotencyKey);
        }
        self::assertSame('ch_1', self::client(['timeout' => 10])->charges->capture('ch_1')['id']);
    }

    public function testNeverRetriesAnOperationMarkedNotRetryable(): void
    {
        self::queue(self::reply(503, ['error' => ['type' => 'api_error', 'code' => 'unavailable', 'message' => 'down']]), self::ok(self::charge('ch_1')));
        try {
            self::client()->charges->capture('ch_1');
            self::fail('no exception');
        } catch (InternalServerException $error) {
            self::assertSame(503, $error->status);
        }
        self::assertCount(1, self::seen());
    }

    public function testHonorsRetryAfterAndMaxRetries(): void
    {
        $limited = self::reply(429, [], ['retry-after' => '0']);
        self::queue($limited, self::ok(self::charge('ch_1')), $limited);
        $client = self::client();
        $client->charges->retrieve('ch_1');
        try {
            $client->charges->retrieve('ch_1', new RequestOptions(maxRetries: 0));
            self::fail('no exception');
        } catch (RateLimitException $error) {
            self::assertSame(0.0, $error->retryAfter);
            self::assertSame(ErrorKind::RATE_LIMITED, ErrorKind::of($error));
            self::assertTrue(ErrorKind::isRetryable($error));
        }
        self::assertCount(3, self::seen());
    }

    public function testRetriesNetworkFailuresThenReportsThem(): void
    {
        self::queue(self::reply(drop: true), self::ok(self::charge('ch_1')));
        self::assertSame('ch_1', self::client()->charges->retrieve('ch_1')['id']);
        self::queue(self::reply(drop: true), self::reply(drop: true));
        try {
            self::client(['max_retries' => 1])->charges->retrieve('ch_1');
            self::fail('no exception');
        } catch (ConnectionException $error) {
            self::assertSame(ErrorKind::NETWORK, ErrorKind::of($error));
            self::assertTrue(ErrorKind::isRetryable($error));
        }
    }

    public function testReadsTypedErrorsFromTheErrorEnvelope(): void
    {
        self::queue(self::reply(404, ['error' => ['type' => 'invalid_request', 'code' => 'resource_missing', 'message' => 'No such charge', 'param' => 'id', 'request_id' => 'req_body']]));
        try {
            self::client()->charges->retrieve('ch_x');
            self::fail('no exception');
        } catch (NotFoundException $error) {
            self::assertInstanceOf(ApiException::class, $error);
            self::assertSame(ErrorCode::RESOURCE_MISSING, $error->errorCode);
            self::assertSame('invalid_request', $error->type);
            self::assertSame('id', $error->param);
            self::assertSame('req_body', $error->requestId);
            self::assertStringStartsWith('No such charge', $error->getMessage());
            self::assertSame(ErrorKind::NOT_FOUND, ErrorKind::of($error));
        }
    }

    public function testReadsTheLegacyErrorEnvelope(): void
    {
        self::queue(self::reply(409, ['success' => false, 'message' => 'Conflict', 'error' => ['code' => 409, 'message' => 'busy', 'details' => ['code' => 'in_use', 'field' => 'x']]]));
        try {
            self::client()->charges->retrieve('ch_1');
            self::fail('no exception');
        } catch (ConflictException $error) {
            self::assertSame('in_use', $error->errorCode);
            self::assertSame('x', $error->param);
            self::assertSame('req_1', $error->requestId);
        }
    }

    /** @return array<string, mixed> */
    private static function page(int $n, string ...$ids): array
    {
        return self::reply(200, ['data' => array_map(self::charge(...), $ids), 'total' => 3, 'page' => $n, 'limit' => 2, 'pages' => 2]);
    }

    public function testPaginatesThroughEveryPage(): void
    {
        self::queue(self::page(1, 'a', 'b'), self::page(2, 'c'));
        $ids = [];
        foreach (self::client()->charges->list(['limit' => 2]) as $charge) {
            $ids[] = $charge['id'];
        }
        self::assertSame(['a', 'b', 'c'], $ids);
        $requests = self::seen();
        self::assertCount(2, $requests);
        self::assertSame(['2'], self::query($requests[1], 'page'));
        self::assertSame(['2'], self::query($requests[1], 'limit'));
    }

    public function testReturnsOnePageWithItsCounters(): void
    {
        self::queue(self::reply(200, ['data' => [self::charge('a')], 'total' => 7, 'page' => 1, 'limit' => 1, 'pages' => 7]));
        $page = self::client()->charges->list();
        self::assertCount(1, $page->data);
        self::assertSame([7, 7], [$page->total, $page->pages]);
        self::assertTrue($page->hasNextPage());
    }

    public function testReturnsTheHttpExchangeOfTheLastCall(): void
    {
        self::queue(self::ok(self::charge('ch_1')));
        $client = self::client();
        self::assertNull($client->getLastResponse());
        $client->charges->retrieve('ch_1');
        $response = $client->getLastResponse();
        self::assertNotNull($response);
        self::assertSame(200, $response->statusCode);
        self::assertSame('req_1', $response->requestId);
        self::assertSame('req_1', $response->header('X-Request-Id'));
    }

    public function testDeletesWithAnEmptyResponse(): void
    {
        self::queue(self::reply(204));
        self::client()->charges->delete('ch_1');
        self::assertSame('DELETE', self::seen()[0]['method']);
    }

    private static function sign(string $secret, string $payload): string
    {
        return hash_hmac('sha256', $payload, $secret);
    }

    private static function timestamped(string $secret, int $t): string
    {
        return "t={$t},v1=" . self::sign($secret, "{$t}." . self::EVENT);
    }

    public function testWebhooksAcceptATimestampedSignatureAndParseTheEvent(): void
    {
        $event = Webhook::constructEvent(self::EVENT, self::timestamped('whsec_1', time()), 'whsec_1');
        self::assertSame('evt_1', $event['id']);
        self::assertSame(['id' => 'ch_1'], $event['data']);
    }

    public function testWebhooksReadHeadersAndAcceptAnySecretDuringRotation(): void
    {
        Webhook::verifySignature(self::EVENT, ['Acme-Signature' => [self::timestamped('whsec_new', time())]], ['whsec_old', 'whsec_new']);
    }

    public function testWebhooksRejectStaleTamperedAndMissingSignatures(): void
    {
        $now = time();
        $checks = [
            [self::EVENT, self::timestamped('whsec_1', $now - 3600), 'whsec_1', 'tolerance'],
            ['{}', self::timestamped('whsec_1', $now), 'whsec_1', 'does not match'],
            [self::EVENT, null, 'whsec_1', 'Missing'],
            [self::EVENT, self::timestamped('whsec_1', $now), 'wrong', 'does not match'],
        ];
        foreach ($checks as [$payload, $header, $secret, $message]) {
            try {
                Webhook::verifySignature($payload, $header, $secret);
                self::fail("no exception for {$message}");
            } catch (WebhookSignatureException $error) {
                self::assertStringContainsString($message, $error->getMessage());
            }
        }
    }

    public function testWebhooksAcceptTheLegacyHexSignature(): void
    {
        Webhook::verifySignature(self::EVENT, 'sha256=' . self::sign('whsec_1', self::EVENT), 'whsec_1');
    }
}
