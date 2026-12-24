<?php

declare(strict_types=1);

namespace Ocean\Tests\Http;

use Ocean\Http\Response;
use Ocean\Worker\Frame\ResponseFrame;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Response::class)]
final class ResponseTest extends TestCase
{
    public function testText(): void
    {
        $response = Response::text('order 7 was cancelled', 410);

        self::assertSame(410, $response->status);
        self::assertSame([['content-type', 'text/plain; charset=utf-8']], $response->headers);
        self::assertSame('order 7 was cancelled', $response->body);
        self::assertSame(200, Response::text('ok')->status);
    }

    public function testJsonKeepsSlashesAndUnicode(): void
    {
        $response = Response::json(['path' => '/orders/42', 'name' => 'café', 'n' => 1.5], 201);

        self::assertSame(201, $response->status);
        self::assertSame([['content-type', 'application/json']], $response->headers);
        self::assertSame('{"path":"/orders/42","name":"café","n":1.5}', $response->body);
    }

    public function testJsonRefusesWhatJsonCannotHold(): void
    {
        $this->expectException(\JsonException::class);

        Response::json(['bytes' => "\xff"]);
    }

    public function testHtml(): void
    {
        $response = Response::html('<p>hi</p>', 201);

        self::assertSame([201, [['content-type', 'text/html; charset=utf-8']], '<p>hi</p>'], [$response->status, $response->headers, $response->body]);
    }

    public function testWithHeaderReplacesTheHeaderWhateverItsCase(): void
    {
        $response = Response::text('hi')
            ->withAddedHeader('Set-Cookie', 'a=1')
            ->withHeader('Content-Type', 'text/html; charset=utf-8')
            ->withHeader('x-one', '1')
            ->withHeader('X-ONE', '2');

        self::assertSame(
            [['Set-Cookie', 'a=1'], ['Content-Type', 'text/html; charset=utf-8'], ['X-ONE', '2']],
            $response->headers,
        );
    }

    public function testEmptyAndHeadersInOrder(): void
    {
        $response = Response::empty()
            ->withHeader('location', '/orders/42')
            ->withAddedHeader('set-cookie', 'a=1')
            ->withAddedHeader('set-cookie', 'b=2');

        self::assertSame(204, $response->status);
        self::assertSame('', $response->body);
        self::assertSame([['location', '/orders/42'], ['set-cookie', 'a=1'], ['set-cookie', 'b=2']], $response->headers);
        self::assertSame(201, Response::empty(201)->status);
    }

    public function testWithHeaderLeavesTheOriginalAlone(): void
    {
        $original = Response::text('x');
        $original->withHeader('x-extra', '1');

        self::assertCount(1, $original->headers);
    }

    public function testBecomesTheFrameTheWorkerSends(): void
    {
        self::assertEquals(
            new ResponseFrame(201, [['content-type', 'application/json'], ['location', '/orders/1']], '{"id":1}'),
            Response::json(['id' => 1], 201)->withHeader('location', '/orders/1')->toFrame(),
        );
    }
}
