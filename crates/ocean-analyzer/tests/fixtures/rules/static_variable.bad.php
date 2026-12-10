<?php

declare(strict_types=1);

namespace Fixture\StaticVariableBad;

use Ocean\Lint\Allow;

function counter(): int
{
    static $count = 0; // expect: static-variable
    $count++;

    return $count;
}

final class Registry
{
    /**
     * @return list<string>
     */
    public function remember(string $name): array
    {
        /** @var list<string> $names */
        static $names = []; // expect: static-variable
        $names[] = $name;

        return $names;
    }
}

function inALoop(): int
{
    $total = 0;
    for ($i = 0; $i < 3; $i++) {
        static $calls = 0; // expect: static-variable
        $calls++;
        $total += $calls;
    }

    return $total;
}

#[Allow('unused-result', reason: 'an allowance for another lint does not cover this one')]
function otherLint(): int
{
    static $seen = 0; // expect: static-variable
    $seen++;

    return $seen;
}

final class Scoped
{
    /**
     * An allowance covers the method it is on, not a closure inside it.
     */
    #[Allow('static-variable', reason: 'a per-worker cache, the same for every request')]
    public function make(): \Closure
    {
        static $made = 0;
        $made++;

        return static function () use ($made): int {
            static $inner = 0; // expect: static-variable
            $inner++;

            return $inner + $made;
        };
    }
}
