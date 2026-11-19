<?php

declare(strict_types=1);

namespace Ocean\Tests\Http;

use Ocean\Http\Request;
use Ocean\Worker\Frame\RequestFrame;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Request::class)]
final class RequestTest extends TestCase
{
    public function testSplitsTheTargetAndKeepsTheRest(): void
    {
        $request = Request::fromFrame(new RequestFrame(1, 0, [], 'POST', '/orders/42?expand=lines&x=%2F', [], "\x00\xff"));

        self::assertSame('POST', $request->method);
        self::assertSame('/orders/42', $request->path);
        self::assertSame('expand=lines&x=%2F', $request->query);
        self::assertSame("\x00\xff", $request->body);

        $bare = Request::fromFrame(new RequestFrame(1, 0, [], 'GET', '/', [], ''));
        self::assertSame(['/', ''], [$bare->path, $bare->query]);
    }

    public function testFindsHeadersWithoutCaseAndKeepsRepeatsInOrder(): void
    {
        $request = Request::fromFrame(new RequestFrame(1, 0, [], 'GET', '/', [
            ['Accept', 'text/html'],
            ['x-raw', "\xff"],
            ['accept', 'application/json'],
        ], ''));

        self::assertSame('text/html', $request->header('ACCEPT'));
        self::assertSame(['text/html', 'application/json'], $request->headerValues('accept'));
        self::assertSame("\xff", $request->header('X-Raw'));
        self::assertNull($request->header('cookie'));
        self::assertSame([], $request->headerValues('cookie'));
    }

    public function testReadsSingleQueryParameters(): void
    {
        $request = Request::fromFrame(new RequestFrame(1, 0, [], 'GET', '/?q=kopi+laut&x=%2F&list[]=1&map[a]=2&empty=', [], ''));

        self::assertSame('kopi laut', $request->queryParam('q'));
        self::assertSame('/', $request->queryParam('x'));
        self::assertSame('', $request->queryParam('empty'));
        self::assertNull($request->queryParam('list'));
        self::assertNull($request->queryParam('map'));
        self::assertNull($request->queryParam('missing'));
    }
}
