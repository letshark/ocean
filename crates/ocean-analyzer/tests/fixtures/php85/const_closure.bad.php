<?php

declare(strict_types=1);

namespace Fixture\ConstClosureBad;

/**
 * @param \Closure(int): bool $rule
 */
function check(int $number, \Closure $rule = static function (int $number): bool {
    return $number > 0;
}): bool {
    return $rule($number);
}

/** @var \Closure(string): int */
const LENGTH = strlen(...);

function wrongArgument(): bool
{
    return check('three'); // expect: invalid-argument
}

function wrongConstantCall(): int
{
    return (LENGTH)(42); // expect: invalid-argument
}
