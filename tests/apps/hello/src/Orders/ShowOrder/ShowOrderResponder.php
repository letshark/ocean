<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\ShowOrder;

use Ocean\Http\Response;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderError;

/**
 * Turns the Handler's Result into a response. The match over OrderError
 * names every case: a new case is a missing arm, which the build will
 * refuse (and PHP fails on with UnhandledMatchError meanwhile).
 */
final readonly class ShowOrderResponder
{
    /**
     * @param Result<Order, OrderError> $result
     */
    public function respond(int $id, Result $result): Response
    {
        return $result->match(
            ok: static fn (Order $order): Response => Response::json([
                'id' => $order->id,
                'quantity' => $order->quantity,
            ]),
            err: static fn (OrderError $error): Response => match ($error) {
                OrderError::NotFound => Response::text("order {$id} not found", 404),
                OrderError::Cancelled => Response::text("order {$id} was cancelled", 410),
            },
        );
    }
}
