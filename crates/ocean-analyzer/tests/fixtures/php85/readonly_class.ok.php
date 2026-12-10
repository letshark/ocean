<?php

declare(strict_types=1);

namespace Fixture\ReadonlyClass;

final readonly class Money
{
    public function __construct(
        public int $amount,
        public string $currency,
    ) {}

    public function add(self $other): self
    {
        return new self($this->amount + $other->amount, $this->currency);
    }
}

$total = new Money(100, 'IDR')->add(new Money(50, 'IDR'));
echo $total->amount, ' ', $total->currency, "\n";
