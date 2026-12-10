<?php

declare(strict_types=1);

namespace Fixture\StaticVariable;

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

#[Allow('static-variable', reason: 'compiled patterns, the same for every request')]
function pattern(string $name): string
{
    /** @var array<string, string> $patterns */
    static $patterns = [];

    return $patterns[$name] ??= '/' . preg_quote($name, '/') . '/';
}

#[Allow('static-variable', reason: 'a per-worker memo of a pure computation')]
final class Memo
{
    public function square(int $value): int
    {
        /** @var array<int, int> $squares */
        static $squares = [];

        return $squares[$value] ??= $value * $value;
    }
}

function main(): int
{
    return Money::of(2)->doubler()(3) + strlen(pattern('a')) + new Memo()->square(4);
}
