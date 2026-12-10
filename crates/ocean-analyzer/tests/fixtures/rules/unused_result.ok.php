<?php

declare(strict_types=1);

namespace Fixture\UnusedResult;

use Ocean\Lint\Allow;
use Ocean\Result;

enum PayError
{
    case Declined;
}

/**
 * @return Result<int, PayError>
 */
function charge(int $amount): Result
{
    return $amount > 0 ? Result::ok($amount) : Result::err(PayError::Declined);
}

/**
 * @param Result<int, PayError> $result
 */
function describe(Result $result): string
{
    return $result->match(
        ok: static fn (int $amount): string => "charged {$amount}",
        err: static fn (PayError $error): string => match ($error) {
            PayError::Declined => 'declined',
        },
    );
}

/**
 * @return Result<int, PayError>
 */
function chargeTwice(int $amount): Result
{
    $first = charge($amount);
    if ($first->isErr()) {
        return $first;
    }

    return charge($amount);
}

#[Allow('unused-result', reason: 'the audit charge is best effort; its failure is logged by the gateway')]
function audit(): void
{
    charge(1);
}

#[Allow('unused-result', reason: 'warm-up calls whose outcome does not matter')]
final readonly class Warmup
{
    public function run(): void
    {
        charge(1);
    }
}

function main(): string
{
    audit();
    new Warmup()->run();

    return describe(charge(10)) . ' ' . describe(chargeTwice(-1)) . ' ' . (charge(5)->isOk() ? 'yes' : 'no');
}
