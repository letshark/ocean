<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\ShowOrder;

use Ocean\Di\RequestScoped;
use Ocean\Http\Request;
use Ocean\Http\Response;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderError;

/**
 * Turns the Handler's Result into a response, in the form the client asks
 * for: plain text when its Accept header names `text/plain`, JSON
 * otherwise. It holds the request, so it is request-scoped, and so is the
 * Action that uses it; the Handler it is paired with stays worker-scoped.
 *
 * The match over OrderError names every case: a new case is a missing
 * arm, which the build will refuse (and PHP fails on with
 * UnhandledMatchError meanwhile).
 */
#[RequestScoped]
final readonly class ShowOrderResponder
{
    public function __construct(
        private Request $request,
    ) {}

    /**
     * @param Result<Order, OrderError> $result
     */
    public function respond(int $id, Result $result): Response
    {
        return $result->match(
            ok: fn (Order $order): Response => $this->wantsText()
                ? Response::text("order {$order->id}: {$order->quantity} items")
                : Response::json(['id' => $order->id, 'quantity' => $order->quantity]),
            err: static fn (OrderError $error): Response => match ($error) {
                OrderError::NotFound => Response::text("order {$id} not found", 404),
                OrderError::Cancelled => Response::text("order {$id} was cancelled", 410),
            },
        );
    }

    private function wantsText(): bool
    {
        return str_contains($this->request->header('accept') ?? '', 'text/plain');
    }
}
