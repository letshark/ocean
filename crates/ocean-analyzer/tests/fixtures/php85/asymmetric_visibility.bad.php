<?php

declare(strict_types=1);

namespace Fixture\AsymmetricVisibilityBad;

final class Counter
{
    public private(set) int $count = 0;

    public private(set) static int $instances = 0;
}

function resetCounter(Counter $counter): void
{
    $counter->count = 0; // expect: invalid-property-write
    Counter::$instances = 0; // expect: static-state // gap: invalid-property-write (asymmetric visibility on static properties, new in PHP 8.5, is not enforced)
}
