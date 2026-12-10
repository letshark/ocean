<?php

declare(strict_types=1);

namespace Fixture\NoDiscard;

#[\NoDiscard('the new total must be used')]
function add(int $a, int $b): int
{
    return $a + $b;
}

final readonly class Account
{
    public function __construct(
        public int $balance,
    ) {}

    #[\NoDiscard]
    public function deposit(int $amount): self
    {
        return new self($this->balance + $amount);
    }
}

$total = add(1, 2);
(void) add(3, 4);
$account = new Account(10)->deposit(5);
echo $total, ' ', $account->balance, "\n";
