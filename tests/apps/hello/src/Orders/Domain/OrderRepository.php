<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\Domain;

/** The port through which the domain reaches stored orders. */
interface OrderRepository
{
    public function find(int $id): ?Order;

    /** Stores a new order and returns it with its id. */
    public function add(int $quantity): Order;
}
