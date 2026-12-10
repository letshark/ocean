<?php

declare(strict_types=1);

namespace Ocean\Tests\Lint;

use Ocean\Lint\Allow;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

/**
 * `#[Allow]` as PHP sees it. Which lints it names and that the reason is
 * not empty are checked by `sea check`, through the constructor's types
 * (crates/ocean-analyzer/tests/fixtures/rules).
 */
#[CoversClass(Allow::class)]
final class AllowTest extends TestCase
{
    public function testItGoesOnFunctionsMethodsAndClassesMoreThanOnce(): void
    {
        $flags = (new \ReflectionClass(Allow::class))->getAttributes(\Attribute::class)[0]->newInstance()->flags;

        self::assertSame(
            \Attribute::TARGET_FUNCTION | \Attribute::TARGET_METHOD | \Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE,
            $flags,
        );
    }

    public function testItCarriesTheLintAndTheReason(): void
    {
        $allowed = #[Allow('blocking-call', reason: 'boot only')] #[Allow('static-variable', reason: 'a per-worker cache')] static fn (): int => 1;
        $allowances = array_map(
            static fn (\ReflectionAttribute $attribute): array => [$attribute->newInstance()->lint, $attribute->newInstance()->reason],
            (new \ReflectionFunction($allowed))->getAttributes(Allow::class),
        );

        self::assertSame([['blocking-call', 'boot only'], ['static-variable', 'a per-worker cache']], $allowances);
    }
}
