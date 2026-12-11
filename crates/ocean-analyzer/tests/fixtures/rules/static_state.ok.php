<?php

declare(strict_types=1);

namespace Fixture\StaticState;

use Ocean\Lint\Allow;

/**
 * Static methods, static closures and static return types are not state.
 */
final readonly class Money
{
    private function __construct(
        public int $cents,
    ) {}

    public static function of(int $cents): static
    {
        return new static($cents);
    }

    /**
     * @return \Closure(int): int
     */
    public function doubler(): \Closure
    {
        return static fn (int $cents): int => $cents * 2;
    }
}

#[Allow('static-state', reason: 'compiled patterns, the same for every request')]
function pattern(string $name): string
{
    /** @var array<string, string> $patterns */
    static $patterns = [];

    return $patterns[$name] ??= '/' . preg_quote($name, '/') . '/';
}

/**
 * Written once, at worker boot, before any request: allowed where it
 * happens.
 */
final class Settings
{
    private static string $region = 'eu';

    #[Allow('static-state', reason: 'set once at worker boot, before any request')]
    public static function boot(string $region): void
    {
        self::$region = $region;
    }

    /**
     * Reading a static property is not writing it.
     */
    public static function region(): string
    {
        return self::$region;
    }
}

#[Allow('static-state', reason: 'a per-worker memo of a pure computation')]
final class Memo
{
    /** @var array<int, int> */
    private static array $squares = [];

    public function square(int $value): int
    {
        return self::$squares[$value] ??= $value * $value;
    }
}

// File-level code runs once, when the worker loads the file.
static $loadedAt = 0;
$loadedAt++;
Settings::boot('us');

function main(): int
{
    return Money::of(2)->doubler()(3) + strlen(pattern('a')) + new Memo()->square(4) + strlen(Settings::region());
}
