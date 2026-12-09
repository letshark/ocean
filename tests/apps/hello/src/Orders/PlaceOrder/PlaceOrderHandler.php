<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

use Ocean\Di\Env;
use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderRepository;

/** The domain rule: an order holds from 1 item up to the configured maximum. */
final readonly class PlaceOrderHandler
{
    public function __construct(
        private OrderRepository $orders,
        #[Env('HELLO_MAX_QUANTITY')]
        private int $maxQuantity,
    ) {}

    /**
     * @return Result<Order, PlaceOrderError>
     */
    public function handle(PlaceOrderInput $input): Result
    {
        if ($input->quantity < 1 || $input->quantity > $this->maxQuantity) {
            return Result::err(PlaceOrderError::QuantityOutOfRange);
        }

        return Result::ok($this->orders->add($input->quantity));
    }
}
