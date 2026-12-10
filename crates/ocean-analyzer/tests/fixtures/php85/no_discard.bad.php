<?php

declare(strict_types=1);

namespace Fixture\NoDiscardBad;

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

function discard(Account $account): void
{
    add(1, 2); // expect: unused-function-call
    $account->deposit(5); // expect: unused-method-call
}
