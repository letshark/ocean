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

    public function testReadsQueryParametersAsWritten(): void
    {
        $request = Request::fromFrame(new RequestFrame(
            1,
            0,
            [],
            'GET',
            '/?q=kopi+laut&x=%2F&list[]=1&list[]=2&user.name=x&a%20b=c&empty=&flag&a=1&a=2&&e=%C3%A9',
            [],
            '',
        ));

        self::assertSame('kopi laut', $request->queryParam('q'));
        self::assertSame('/', $request->queryParam('x'));
        self::assertSame('', $request->queryParam('empty'));
        self::assertSame('', $request->queryParam('flag'));
        self::assertSame('x', $request->queryParam('user.name'));
        self::assertNull($request->queryParam('user_name'));
        self::assertSame('c', $request->queryParam('a b'));
        self::assertSame('é', $request->queryParam('e'));
        self::assertSame(['1', '2'], $request->queryValues('list[]'));
        self::assertSame('1', $request->queryParam('a'));
        self::assertSame(['1', '2'], $request->queryValues('a'));
        self::assertNull($request->queryParam('missing'));
        self::assertSame([], $request->queryValues('missing'));
    }

    public function testThePathIsAsSent(): void
    {
        self::assertSame('/p/%31', Request::fromFrame(new RequestFrame(1, 0, [], 'GET', '/p/%31?x=1', [], ''))->path);
    }
}
