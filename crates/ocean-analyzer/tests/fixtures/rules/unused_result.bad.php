<?php

declare(strict_types=1);

namespace Fixture\UnusedResultBad;

use Ocean\Lint\Allow;
use Ocean\Result;

enum PayError
{
    case Declined;
}

final readonly class Payments
{
    /**
     * @return Result<int, PayError>
     */
    public function charge(int $amount): Result
    {
        return Result::ok($amount);
    }

    /**
     * @return Result<int, PayError>
     */
    public static function refund(int $amount): Result
    {
        return Result::ok($amount);
    }
}

/**
 * @return Result<int, PayError>
 */
function charge(int $amount): Result
{
    return Result::ok($amount);
}

function discard(Payments $payments, ?Payments $maybe): void
{
    charge(10); // expect: unused-result
    $payments->charge(10); // expect: unused-result
    Payments::refund(5); // expect: unused-result
    $maybe?->charge(1); // expect: unused-result
    (charge(2)); // expect: unused-result, no-redundant-parentheses
    (void) charge(3); // expect: unused-result
    for ($i = 0; $i < 3; $i++) {
        charge($i); // expect: unused-result
    }
}

/**
 * Result's own methods return a Result and carry #[\NoDiscard] for PHP's
 * runtime warning; `unused-result` reports them once, without Mago's
 * report of the discarded #[\NoDiscard] call on top.
 */
function resultMethods(): void
{
    Result::ok(1); // expect: unused-result
    Result::err(PayError::Declined); // expect: unused-result
    charge(1)->map(static fn (int $amount): int => $amount * 2); // expect: unused-result
    charge(1)->andThen(static fn (int $amount): Result => charge($amount)); // expect: unused-result
}

#[Allow('blocking-call', reason: 'a different lint does not allow this one')]
function otherLint(): void
{
    charge(1); // expect: unused-result
}

/**
 * An allowance Mago refuses allows nothing.
 */
#[Allow('unused-result')] // expect: too-few-arguments
function noReason(): void
{
    charge(1); // expect: unused-result
}

#[Allow('unused-result', reason: '')] // expect: invalid-argument
function emptyReason(): void
{
    charge(1); // expect: unused-result
}

const LINT = 'unused-result';

/**
 * Nor does one whose lint is a constant: Mago accepts the type, Ocean
 * refuses the form.
 */
#[Allow(LINT, reason: 'the name comes from a constant')] // expect: invalid-allow
function constantLint(): void
{
    charge(1); // expect: unused-result
}

/**
 * Nor one whose lint is a concatenation, though it starts and ends with a
 * quote.
 */
#[Allow('unused-' . 'result', reason: 'the name is built')] // expect: invalid-allow, no-redundant-string-concat
function concatenatedLint(): void
{
    charge(1); // expect: unused-result
}

/**
 * The allowance speaks for Result values only: a #[\NoDiscard] function of
 * another type is still Mago's to report.
 */
#[\NoDiscard]
function tally(): int
{
    return 1;
}

#[Allow('unused-result', reason: 'only Result values are allowed to be discarded here')]
function otherNoDiscard(): void
{
    tally(); // expect: unused-function-call
}

#[Allow('unused-reslt', reason: 'typo in the lint name')] // expect: invalid-argument
function unknownLint(): void
{
    charge(1); // expect: unused-result
}

/**
 * Marked for Mago's own check as well: reported once, as `unused-result`.
 *
 * @return Result<int, PayError>
 */
#[\NoDiscard]
function chargeMarked(int $amount): Result
{
    return Result::ok($amount);
}

function bothChecks(): void
{
    chargeMarked(1); // expect: unused-result
}

final readonly class Scoped
{
    /**
     * An allowance covers the function it is on, not closures inside it:
     * the closure is a function of its own and needs its own #[Allow].
     */
    #[Allow('unused-result', reason: 'the method discards on purpose')]
    public function run(): void
    {
        charge(1);
        $later = static function (): void {
            charge(2); // expect: unused-result
        };
        $later();
        $allowed = #[Allow('unused-result', reason: 'the closure discards on purpose too')] static function (): void {
            charge(3);
        };
        $allowed();
    }
}

/**
 * A class's allowance covers its methods' bodies, not closures inside them.
 */
#[Allow('unused-result', reason: 'the class discards on purpose')]
final readonly class ClassScoped
{
    public function run(): \Closure
    {
        charge(1);

        return static function (): void {
            charge(2); // expect: unused-result
        };
    }
}
