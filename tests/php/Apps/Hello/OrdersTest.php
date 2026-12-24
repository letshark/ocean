<?php

declare(strict_types=1);

namespace Ocean\Tests\Apps\Hello;

use Ocean\Http\Request;
use Ocean\Http\Response;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderError;
use Ocean\TestApps\Hello\Orders\Infra\InMemoryOrderRepository;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderAction;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderError;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderHandler;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderInput;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderResponder;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderAction;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderHandler;
use Ocean\TestApps\Hello\Orders\ShowOrder\ShowOrderResponder;
use Ocean\Worker\Frame\RequestFrame;
use PHPUnit\Framework\Attributes\CoversNothing;
use PHPUnit\Framework\TestCase;

/**
 * The hello app's order slice, each part on its own (ADR-0003): the Handler
 * is plain domain code returning a Result, the Responder turns every error
 * case into a response, and the Action only joins them. Nothing here boots
 * a worker or the runtime.
 */
#[CoversNothing]
final class OrdersTest extends TestCase
{
    public function testTheHandlerReturnsAResultWithoutHttp(): void
    {
        $handler = new ShowOrderHandler(new InMemoryOrderRepository());

        self::assertEquals(Result::ok(new Order(42, 2, false)), $handler->handle(42));
        self::assertEquals(Result::err(OrderError::Cancelled), $handler->handle(7));
        self::assertEquals(Result::err(OrderError::NotFound), $handler->handle(1));
    }

    public function testTheResponderAnswersEveryErrorCase(): void
    {
        $responder = new ShowOrderResponder(self::request([]));
        $statuses = [];
        foreach (OrderError::cases() as $error) {
            $statuses[$error->name] = $responder->respond(9, Result::err($error))->status;
        }

        self::assertSame(['NotFound' => 404, 'Cancelled' => 410], $statuses);
        self::assertSame('{"id":42,"quantity":2}', $responder->respond(42, Result::ok(new Order(42, 2, false)))->body);
    }

    public function testTheResponderAnswersInTheFormTheClientAsksFor(): void
    {
        $order = Result::ok(new Order(42, 2, false));

        $text = (new ShowOrderResponder(self::request([['Accept', 'text/plain']])))->respond(42, $order);
        self::assertSame(['order 42: 2 items', [['content-type', 'text/plain; charset=utf-8']]], [$text->body, $text->headers]);

        $json = (new ShowOrderResponder(self::request([['accept', 'application/json']])))->respond(42, $order);
        self::assertSame([['content-type', 'application/json']], $json->headers);

        $form = static fn (?string $accept): string => (new ShowOrderResponder(self::request($accept === null ? [] : [['Accept', $accept]])))
            ->respond(42, $order)
            ->headers[0][1];
        self::assertSame(
            [
                'application/json',
                'application/json',
                'application/json',
                'text/plain; charset=utf-8',
                'text/plain; charset=utf-8',
                'text/plain; charset=utf-8',
                'application/json',
            ],
            [
                $form(null),
                $form('text/plain;q=0, application/json'),
                $form('*/*'),
                $form('text/plain;q=0.5, application/json;q=0.4'),
                $form('text/*'),
                $form('TEXT/Plain'),
                $form('text/plain;q=0.5, */*'),
            ],
            'the most specific range decides; a tie or no header is JSON',
        );
    }

    public function testPlacingAnOrderChainsInputHandlerAndResponder(): void
    {
        $action = new PlaceOrderAction(
            new PlaceOrderHandler(new InMemoryOrderRepository(), 100),
            new PlaceOrderResponder(),
        );
        $place = static fn (string $body): Response => $action(Request::fromFrame(new RequestFrame(1, 4, [], 'POST', '/orders', [], $body)));

        $placed = $place('{"quantity":3}');
        self::assertSame([201, '{"id":100,"quantity":3}'], [$placed->status, $placed->body]);
        self::assertContains(['location', '/orders/100'], $placed->headers);

        self::assertSame(201, $place('{"quantity":3,"deep":[[[[1]]]]}')->status, 'deep but valid JSON');
        self::assertSame(400, $place('not json')->status);
        self::assertSame(422, $place('{"quantity":"3"}')->status);
        self::assertSame(422, $place('[3]')->status);
        self::assertSame(422, $place('{"quantity":0}')->status);
        self::assertSame(422, $place('{"quantity":101}')->status);
    }

    public function testEveryPlaceOrderErrorHasItsOwnResponse(): void
    {
        $responder = new PlaceOrderResponder();
        $bodies = [];
        foreach (PlaceOrderError::cases() as $error) {
            $bodies[] = $responder->respond(Result::err($error))->body;
        }

        self::assertCount(\count(PlaceOrderError::cases()), array_unique($bodies));
        self::assertEquals(Result::err(PlaceOrderError::NotJson), PlaceOrderInput::fromJson('{'));
    }

    public function testTheActionOnlyJoinsHandlerAndResponder(): void
    {
        $action = new ShowOrderAction(new ShowOrderHandler(new InMemoryOrderRepository()), new ShowOrderResponder(self::request([])));

        self::assertSame(200, $action(42)->status);
        self::assertSame('order 1 not found', $action(1)->body);
    }

    /** @param list<array{string, string}> $headers */
    private static function request(array $headers): Request
    {
        return Request::fromFrame(new RequestFrame(1, 1, [42], 'GET', '/orders/42', $headers, ''));
    }
}
