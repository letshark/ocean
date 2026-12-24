<?php

declare(strict_types=1);

namespace Fixture\AsymmetricVisibility;

final class Counter
{
    public private(set) int $count = 0;

    public private(set) static int $instances = 0;

    public function __construct()
    {
        self::$instances++; // expect: static-state
    }

    public function increment(): void
    {
        $this->count++;
    }
}

$counter = new Counter();
$counter->increment();
echo $counter->count, ' ', Counter::$instances, "\n";
