<?php

declare(strict_types=1);

namespace Fixture\StaticStateBad;

use Ocean\Lint\Allow;

function counter(): int
{
    static $count = 0; // expect: static-state
    $count++;

    return $count;
}

final class Registry
{
    /** @var array<string, int> */
    private static array $hits = [];

    /** @var list<string> */
    private static array $names = [];

    private static int $total = 0;

    private static ?self $instance = null;

    /** @var list<string> */
    public array $items = [];

    /**
     * @return list<string>
     */
    public function remember(string $name): array
    {
        /** @var list<string> $seen */
        static $seen = []; // expect: static-state
        $seen[] = $name;

        return $seen;
    }

    /**
     * Every way of writing a static property while serving a request.
     */
    public function writes(string $key): void
    {
        self::$hits[$key] = 1; // expect: static-state
        static::$names[] = $key; // expect: static-state
        self::$total++; // expect: static-state
        --self::$total; // expect: static-state
        self::$total += 2; // expect: static-state
        Registry::$total = 0; // expect: static-state
        unset(self::$hits[$key]); // expect: static-state
        $alias = &self::$names; // expect: static-state
        $alias[] = $key;
        self::$instance ??= new self(); // expect: static-state
        self::$instance->items[] = $key; // expect: static-state
    }

    /**
     * A constructor runs per request too: no exception.
     */
    public function __construct()
    {
        self::$total = 1; // expect: static-state
    }

    /**
     * Reading is fine.
     */
    public static function total(): int
    {
        return self::$total + count(self::$hits) + count(self::$names);
    }
}

function inALoop(): int
{
    $total = 0;
    for ($i = 0; $i < 3; $i++) {
        static $calls = 0; // expect: static-state
        $calls++;
        $total += $calls;
    }

    return $total;
}

#[Allow('unused-result', reason: 'an allowance for another lint does not cover this one')]
function otherLint(): int
{
    static $seen = 0; // expect: static-state
    $seen++;

    return $seen;
}

/**
 * An allowance on a method or a class covers method bodies, not closures
 * inside them.
 */
#[Allow('static-state', reason: 'a per-worker cache, the same for every request')]
final class Scoped
{
    private static int $made = 0;

    public function make(): \Closure
    {
        self::$made++;

        return static function (): int {
            static $inner = 0; // expect: static-state
            $inner++;
            self::$made++; // expect: static-state

            return $inner;
        };
    }

    #[Allow('static-state', reason: 'counts boots, once per worker')]
    public function boot(): \Closure
    {
        self::$made = 0;

        return static fn (): int => self::$made++; // expect: static-state
    }
}

function globals(): int
{
    global $config; // expect: no-global
    $GLOBALS['counter'] = 1; // expect: no-global

    return (int) $config;
}
