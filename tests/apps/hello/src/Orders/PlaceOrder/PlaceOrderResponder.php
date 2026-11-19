<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

use Ocean\Http\Response;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;

/** Every PlaceOrderError case has its own response. */
final readonly class PlaceOrderResponder
{
    /**
     * @param Result<Order, PlaceOrderError> $result
     */
    public function respond(Result $result): Response
    {
        return $result->match(
            ok: static fn (Order $order): Response => Response::json(
                ['id' => $order->id, 'quantity' => $order->quantity],
                201,
            )->withHeader('location', "/orders/{$order->id}"),
            err: static fn (PlaceOrderError $error): Response => match ($error) {
                PlaceOrderError::NotJson => Response::text('the body is not JSON', 400),
                PlaceOrderError::MissingQuantity => Response::text('quantity must be a whole number', 422),
                PlaceOrderError::QuantityOutOfRange => Response::text('quantity must be 1 to 100', 422),
            },
        );
    }
}
