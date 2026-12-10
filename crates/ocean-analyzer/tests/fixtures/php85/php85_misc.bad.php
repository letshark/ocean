<?php

declare(strict_types=1);

namespace Fixture\Php85MiscBad;

#[\Deprecated('use NEW_LIMIT', since: '1.1')]
const OLD_LIMIT = 10;

function limit(): int
{
    return OLD_LIMIT; // expect: deprecated-constant
}

/**
 * @param list<int> $numbers
 */
function first(array $numbers): int
{
    return array_first($numbers); // expect: nullable-return-statement, invalid-return-statement
}
