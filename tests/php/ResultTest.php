<?php

declare(strict_types=1);

namespace Ocean\Tests;

use Ocean\Result;
use Ocean\Tests\Fixture\OtherError;
use Ocean\Tests\Fixture\TestError;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Result::class)]
final class ResultTest extends TestCase
{
    public function testOkHoldsAValue(): void
    {
        $result = Result::ok(42);

        self::assertTrue($result->isOk());
        self::assertFalse($result->isErr());
        self::assertSame(42, $result->unwrapOr(0));
    }

    public function testOkMayHoldNull(): void
    {
        $result = Result::ok(null);

        self::assertTrue($result->isOk());
        self::assertNull($result->unwrapOr('default'));
    }

    public function testErrHoldsAnErrorCase(): void
    {
        $result = Result::err(TestError::NotFound);

        self::assertTrue($result->isErr());
        self::assertFalse($result->isOk());
        self::assertSame('default', $result->unwrapOr('default'));
        self::assertSame(TestError::NotFound, $result->match(
            ok: static fn (mixed $value): never => self::fail('ok branch called for an error'),
            err: static fn (TestError $error): TestError => $error,
        ));
    }

    public function testMapTransformsAValue(): void
    {
        $result = Result::ok(20)->map(static fn (int $n): int => $n + 1);

        self::assertSame(21, $result->unwrapOr(0));
    }

    public function testMapPassesAnErrorThroughWithoutCallingTheClosure(): void
    {
        $result = Result::err(TestError::Conflict)
            ->map(static fn (mixed $value): never => self::fail('map called for an error'));

        self::assertSame(TestError::Conflict, self::errorOf($result));
    }

    public function testMapErrTransformsAnError(): void
    {
        $result = Result::err(TestError::NotFound)
            ->mapErr(static fn (TestError $error): OtherError => OtherError::Invalid);

        self::assertSame(OtherError::Invalid, self::errorOf($result));
    }

    public function testMapErrPassesAValueThroughWithoutCallingTheClosure(): void
    {
        $result = Result::ok('value')
            ->mapErr(static fn (mixed $error): never => self::fail('mapErr called for a value'));

        self::assertSame('value', $result->unwrapOr(null));
    }

    public function testAndThenChainsStepsThatSucceed(): void
    {
        $result = Result::ok(2)
            ->andThen(static fn (int $n): Result => Result::ok($n * 10))
            ->andThen(static fn (int $n): Result => Result::ok("n={$n}"));

        self::assertSame('n=20', $result->unwrapOr(null));
    }

    public function testAndThenReturnsTheErrorOfAFailingStep(): void
    {
        $result = Result::ok(2)
            ->andThen(static fn (int $n): Result => Result::err(OtherError::Invalid))
            ->andThen(static fn (mixed $value): never => self::fail('step after an error called'));

        self::assertSame(OtherError::Invalid, self::errorOf($result));
    }

    public function testAndThenShortCircuitsOnAnError(): void
    {
        $result = Result::err(TestError::NotFound)
            ->andThen(static fn (mixed $value): never => self::fail('andThen called for an error'));

        self::assertSame(TestError::NotFound, self::errorOf($result));
    }

    public function testAndThenRejectsAClosureThatDoesNotReturnAResult(): void
    {
        $this->expectException(\TypeError::class);

        (void) Result::ok(1)->andThen(static fn (int $n): int => $n);
    }

    public function testMatchCallsOnlyTheOkBranchForAValue(): void
    {
        $out = Result::ok(3)->match(
            ok: static fn (int $n): string => "ok {$n}",
            err: static fn (mixed $error): never => self::fail('err branch called for a value'),
        );

        self::assertSame('ok 3', $out);
    }

    public function testTransformationsLeaveTheOriginalUnchanged(): void
    {
        $original = Result::ok(1);
        $mapped = $original->map(static fn (int $n): int => $n + 1);

        self::assertNotSame($original, $mapped);
        self::assertSame(1, $original->unwrapOr(0));
        self::assertSame(2, $mapped->unwrapOr(0));
    }

    public function testIsAFinalReadonlyClassWithAPrivateConstructor(): void
    {
        $class = new \ReflectionClass(Result::class);

        self::assertTrue($class->isFinal());
        self::assertTrue($class->isReadOnly());
        self::assertTrue($class->getConstructor()?->isPrivate());
    }

    public function testDiscardingANewResultWarns(): void
    {
        $result = Result::ok(1);

        $warnings = self::warningsFrom(static function () use ($result): void {
            $result->map(static fn (int $n): int => $n);
        });

        self::assertCount(1, $warnings);
        self::assertStringContainsString('Ocean\Result::map()', $warnings[0]);
    }

    public function testAVoidCastDiscardsWithoutAWarning(): void
    {
        $result = Result::ok(1);

        $warnings = self::warningsFrom(static function () use ($result): void {
            (void) $result->map(static fn (int $n): int => $n);
        });

        self::assertSame([], $warnings);
    }

    /**
     * The error of $result, through its public API.
     */
    private static function errorOf(Result $result): \UnitEnum
    {
        return $result->match(
            ok: static fn (mixed $value): never => self::fail('expected an error, got a value'),
            err: static fn (\UnitEnum $error): \UnitEnum => $error,
        );
    }

    /**
     * The warnings $f triggers. `#[\NoDiscard]` on a userland method warns
     * with E_USER_WARNING (E_WARNING is for internal functions); any other
     * level reaches PHPUnit and fails the test.
     *
     * @return list<string>
     */
    private static function warningsFrom(\Closure $f): array
    {
        $warnings = [];
        set_error_handler(
            static function (int $level, string $message) use (&$warnings): bool {
                $warnings[] = $message;

                return true;
            },
            \E_USER_WARNING,
        );

        try {
            $f();
        } finally {
            restore_error_handler();
        }

        return $warnings;
    }
}
