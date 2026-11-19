<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderRepository;

/** The domain rule: an order holds 1 to 100 items. */
final readonly class PlaceOrderHandler
{
    public function __construct(
        private OrderRepository $orders,
    ) {}

    /**
     * @return Result<Order, PlaceOrderError>
     */
    public function handle(PlaceOrderInput $input): Result
    {
        if ($input->quantity < 1 || $input->quantity > 100) {
            return Result::err(PlaceOrderError::QuantityOutOfRange);
        }

        return Result::ok($this->orders->add($input->quantity));
    }
}
