<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\Domain;

/** An order: a readonly entity, as the domain sees it. */
final readonly class Order
{
    public function __construct(
        public int $id,
        public int $quantity,
        public bool $cancelled,
    ) {}
}
