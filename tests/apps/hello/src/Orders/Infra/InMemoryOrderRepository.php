<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\Infra;

use Ocean\Di\Binds;
use Ocean\TestApps\Hello\Orders\Domain\Order;
use Ocean\TestApps\Hello\Orders\Domain\OrderRepository;

/**
 * An adapter for the tests: order 42 is open, order 7 cancelled, and a new
 * order gets id 100. It keeps nothing between requests, since a worker must
 * not carry state from one request to the next. The container hands it out
 * wherever an OrderRepository is asked for.
 */
#[Binds(OrderRepository::class)]
final readonly class InMemoryOrderRepository implements OrderRepository
{
    public function find(int $id): ?Order
    {
        return match ($id) {
            42 => new Order(42, 2, false),
            7 => new Order(7, 1, true),
            default => null,
        };
    }

    public function add(int $quantity): Order
    {
        return new Order(100, $quantity, false);
    }
}
