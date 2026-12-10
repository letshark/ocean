<?php

declare(strict_types=1);

namespace Fixture\ReadonlyClassBad;

final readonly class Money
{
    public function __construct(
        public int $amount,
        public string $currency,
    ) {}

    public function double(): void
    {
        $this->amount *= 2; // expect: invalid-property-write
    }
}

function rename(Money $money): void
{
    $money->currency = 'USD'; // expect: invalid-property-write
}
