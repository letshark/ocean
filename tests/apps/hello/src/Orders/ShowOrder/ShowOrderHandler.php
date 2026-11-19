<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\ShowOrder;

use Ocean\Result;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderError;
use Ocean\TestApps\Hello\Orders\Domain\OrderRepository;

/** The domain side of showing an order: no HTTP here, only a Result. */
final readonly class ShowOrderHandler
{
    public function __construct(
        private OrderRepository $orders,
    ) {}

    /**
     * @return Result<Order, OrderError>
     */
    public function handle(int $id): Result
    {
        $order = $this->orders->find($id);

        return match (true) {
            $order === null => Result::err(OrderError::NotFound),
            $order->cancelled => Result::err(OrderError::Cancelled),
            default => Result::ok($order),
        };
    }
}
