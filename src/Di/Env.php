<?php

declare(strict_types=1);

namespace Ocean\Di;

/**
 * Fills a `string` or `int` constructor parameter from an environment
 * variable, read when the worker boots:
 *
 *     public function __construct(#[Env('DATABASE_URL')] private string $dsn) {}
 *
 * The compiled container reads it through Environment. A variable that is
 * not set, or an `int` that is not one, stops the worker at boot with a
 * message naming the variable, so a misconfigured deployment never serves.
 */
#[\Attribute(\Attribute::TARGET_PARAMETER)]
final readonly class Env
{
    public function __construct(
        public string $name,
    ) {}
}
