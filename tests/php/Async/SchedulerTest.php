<?php

declare(strict_types=1);

namespace Ocean\Tests\Async;

use Ocean\Async\Async;
use Ocean\Async\AsyncError;
use Ocean\Async\Join;
use Ocean\Async\Scheduler;
use Ocean\Async\Scope;
use Ocean\Async\Task;
use Ocean\Result;
use Ocean\Tests\Fixture\TestError;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

/**
 * The scheduler on the `ocean` extension's timer: these tests need the
 * extension, and skip without it (ADR-0021 point 3). Times are generous:
 * they tell concurrent from sequential, not precise latencies.
 */
#[CoversClass(Async::class)]
#[CoversClass(Scheduler::class)]
#[CoversClass(Scope::class)]
#[CoversClass(Task::class)]
#[CoversClass(Join::class)]
#[RequiresPhpExtension('ocean')]
final class SchedulerTest extends TestCase
{
    public function testRunReturnsWhatTheFirstTaskReturns(): void
    {
        self::assertSame('done', Scheduler::run(static fn (): string => 'done'));
    }

    public function testSleepSuspendsTheTaskAndReturnsOk(): void
    {
        [$result, $elapsed] = self::runTimed(static fn (): Result => Async::sleep(30));

        self::assertEquals(Result::ok(null), $result);
        self::assertGreaterThanOrEqual(29.0, $elapsed);
    }

    public function testAllReturnsTheValuesInTheOrderOfTheClosuresAndRunsThemConcurrently(): void
    {
        [$result, $elapsed] = self::runTimed(static fn (): Result => Async::all(
            static fn (): Result => Async::sleep(150)->map(static fn (): string => 'slow'),
            static fn (): Result => Async::sleep(10)->map(static fn (): string => 'fast'),
            static fn (): Result => Async::sleep(80)->map(static fn (): string => 'middle'),
        ));

        self::assertEquals(Result::ok(['slow', 'fast', 'middle']), $result);
        self::assertGreaterThanOrEqual(149.0, $elapsed);
        self::assertLessThan(150.0 + 10.0 + 80.0, $elapsed, 'the sleeps overlap');
    }

    public function testAllOfNothingIsAnEmptyList(): void
    {
        self::assertEquals(Result::ok([]), Scheduler::run(static fn (): Result => Async::all()));
    }

    public function testTheFirstErrCancelsTheOtherTasksAndIsReturnedOnceTheyEnded(): void
    {
        $seen = [];
        [$result, $elapsed] = self::runTimed(static function () use (&$seen): Result {
            return Async::all(
                static function () use (&$seen): Result {
                    $first = Async::sleep(5_000);
                    // An ended scope answers at once, without waiting.
                    $second = Async::sleep(5_000);
                    $seen[] = [$first, $second];

                    return $first;
                },
                static fn (): Result => Async::sleep(20)->andThen(static fn (): Result => Result::err(TestError::Conflict)),
                static fn (): Result => Async::sleep(5_000),
            );
        });

        self::assertEquals(Result::err(TestError::Conflict), $result);
        self::assertEquals(
            [[Result::err(AsyncError::Cancelled), Result::err(AsyncError::Cancelled)]],
            $seen,
            'the sibling saw the cancellation, and ran on to its end',
        );
        self::assertLessThan(2_000.0, $elapsed, 'nothing waited for a 5 s timer');
        self::assertNothingRuns();
    }

    public function testAThrowingTaskCancelsTheOthersAndTheExceptionReachesTheCaller(): void
    {
        $sibling = null;
        $caught = Scheduler::run(static function () use (&$sibling): string {
            try {
                (void) Async::all(
                    static function () use (&$sibling): Result {
                        $sibling = Async::sleep(5_000);

                        return $sibling;
                    },
                    static fn (): Result => Async::sleep(10)->andThen(static fn (): never => throw new \RuntimeException('boom')),
                );
            } catch (\RuntimeException $error) {
                return $error->getMessage();
            }

            return 'not thrown';
        });

        self::assertSame('boom', $caught);
        self::assertEquals(Result::err(AsyncError::Cancelled), $sibling);
    }

    public function testAClosureThatReturnsNoResultIsAFailure(): void
    {
        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('Async::all(): the closure at position 1 returned int, not an Ocean\Result');

        Scheduler::run(static fn (): Result => Async::all(
            static fn (): Result => Result::ok(1),
            static fn (): int => 2,
        ));
    }

    public function testNestedCallsCombineAndAnOuterFailureCancelsTheInnerTasks(): void
    {
        $result = Scheduler::run(static fn (): Result => Async::all(
            static fn (): Result => Async::all(
                static fn (): Result => Async::sleep(20)->map(static fn (): int => 1),
                static fn (): Result => Async::sleep(10)->map(static fn (): int => 2),
            ),
            static fn (): Result => Async::sleep(5)->map(static fn (): int => 3),
        ));
        self::assertEquals(Result::ok([[1, 2], 3]), $result);

        // An object, which the arrow functions share; they capture by value.
        $inner = new \ArrayObject();
        [$result, $elapsed] = self::runTimed(static fn (): Result => Async::all(
            static fn (): Result => Async::all(
                static function () use ($inner): Result {
                    $inner[] = Async::sleep(5_000);

                    return Result::ok(null);
                },
                static function () use ($inner): Result {
                    $inner[] = Async::timeout(4_000, static fn (): Result => Async::sleep(5_000));

                    return Result::ok(null);
                },
            ),
            static fn (): Result => Async::sleep(20)->andThen(static fn (): Result => Result::err(TestError::Conflict)),
        ));

        self::assertEquals(Result::err(TestError::Conflict), $result);
        self::assertEquals([Result::err(AsyncError::Cancelled), Result::err(AsyncError::Cancelled)], $inner->getArrayCopy());
        self::assertLessThan(2_000.0, $elapsed);
        self::assertNothingRuns();
    }

    public function testATimeoutCancelsWhatItsTaskWaitsFor(): void
    {
        // An object, which the arrow function shares; it captures by value.
        $after = new \ArrayObject();
        [$result, $elapsed] = self::runTimed(static fn (): Result => Async::timeout(
            50,
            static function () use ($after): Result {
                $result = Async::sleep(5_000);
                $after[] = Async::sleep(5_000);

                return $result;
            },
        ));

        self::assertEquals(Result::err(AsyncError::TimedOut), $result);
        self::assertEquals([Result::err(AsyncError::TimedOut)], $after->getArrayCopy(), 'later calls in the scope answer at once');
        self::assertGreaterThanOrEqual(49.0, $elapsed);
        self::assertLessThan(1_000.0, $elapsed);
        self::assertNothingRuns();
    }

    public function testWithinItsTimeATaskReturnsItsOwnResultAndTheCallerCarriesOn(): void
    {
        $result = Scheduler::run(static fn (): Result => Async::timeout(1_000, static fn (): Result => Async::sleep(10)->map(static fn (): string => 'in time'))
            ->andThen(static fn (string $value): Result => Async::sleep(10)->map(static fn (): string => "{$value}, then on")));

        self::assertEquals(Result::ok('in time, then on'), $result);
    }

    public function testAnOkAfterTheDeadlineIsTimedOut(): void
    {
        $result = Scheduler::run(static fn (): Result => Async::timeout(20, static function (): Result {
            // Ignores the error its wait returns.
            (void) Async::sleep(1_000);

            return Result::ok('ignored');
        }));

        self::assertEquals(Result::err(AsyncError::TimedOut), $result);
    }

    public function testCancellingASpawnedTaskEndsOnlyItsScope(): void
    {
        $seen = [];
        $result = Scheduler::run(static function () use (&$seen): Result {
            $scheduler = Scheduler::current();
            $cancelled = $scheduler->spawn(static function () use (&$seen): void {
                $seen['first'] = Async::sleep(5_000);
                $seen['second'] = Async::sleep(5_000);
            });
            $other = $scheduler->spawn(static function () use (&$seen): void {
                $seen['other'] = Async::sleep(60);
            });

            return Async::sleep(20)->map(static function () use ($cancelled, $other): bool {
                $cancelled->cancel();

                return $other->isDone();
            });
        });

        self::assertEquals(Result::ok(false), $result);
        self::assertEquals(
            ['first' => Result::err(AsyncError::Cancelled), 'second' => Result::err(AsyncError::Cancelled), 'other' => Result::ok(null)],
            $seen,
        );
        self::assertNothingRuns();
    }

    public function testASpawnedTaskThatThrowsFailsAlone(): void
    {
        $tasks = [];
        $result = Scheduler::run(static function () use (&$tasks): Result {
            $scheduler = Scheduler::current();
            $tasks['failing'] = $scheduler->spawn(static function (): never {
                (void) Async::sleep(10);

                throw new \RuntimeException('only this one');
            });
            $tasks['other'] = $scheduler->spawn(static fn (): Result => Async::sleep(40)->map(static fn (): string => 'other'));

            return Async::sleep(60)->map(static fn (): string => 'main');
        });

        self::assertEquals(Result::ok('main'), $result);
        self::assertSame('only this one', $tasks['failing']->failure()?->getMessage());
        self::assertEquals(Result::ok('other'), $tasks['other']->value());
        self::assertNull($tasks['other']->failure());
    }

    public function testAnExceptionOfTheFirstTaskIsThrownByRunOnceTheOthersEnded(): void
    {
        $other = null;
        try {
            Scheduler::run(static function () use (&$other): never {
                $other = Scheduler::current()->spawn(static fn (): Result => Async::sleep(30));

                throw new \RuntimeException('first task');
            });
        } catch (\RuntimeException $error) {
            self::assertSame('first task', $error->getMessage());
        }

        self::assertInstanceOf(Task::class, $other);
        self::assertTrue($other->isDone());
        self::assertEquals(Result::ok(null), $other->value());
    }

    public function testAThousandTasksShareTheWaits(): void
    {
        $waits = 0;
        [$result, $elapsed] = self::runTimed(static function () use (&$waits): Result {
            $result = Async::all(...array_fill(0, 1_000, static fn (): Result => Async::sleep(20)));
            $waits = Scheduler::current()->waits();

            return $result;
        });

        self::assertEquals(Result::ok(array_fill(0, 1_000, null)), $result);
        self::assertLessThan(2_000.0, $elapsed);
        self::assertLessThan(100, $waits, 'one wait resumes many tasks');
    }

    public function testCallsOutsideTheSchedulerAreRefused(): void
    {
        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('Ocean\Async runs inside the scheduler');

        (void) Async::sleep(1);
    }

    public function testThereIsOneSchedulerAtATime(): void
    {
        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('the scheduler is running already');

        Scheduler::run(static fn (): mixed => Scheduler::run(static fn (): null => null));
    }

    public function testAFiberOfItsOwnIsNotATask(): void
    {
        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('not in a Fiber of its own');

        Scheduler::run(static function (): void {
            $fiber = new \Fiber(static fn (): Result => Async::sleep(1));
            $fiber->start();
        });
    }

    public function testATaskSuspendedByApplicationCodeIsAnError(): void
    {
        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('a task suspended its Fiber outside the scheduler');

        try {
            Scheduler::run(static fn (): mixed => \Fiber::suspend());
        } finally {
            // The scheduler is free again.
            self::assertSame(1, Scheduler::run(static fn (): int => 1));
        }
    }

    public function testANegativeDurationIsAValueError(): void
    {
        foreach ([
            'sleep' => static fn (): Result => Async::sleep(-1),
            'timeout' => static fn (): Result => Async::timeout(-1, static fn (): Result => Result::ok(null)),
        ] as $method => $call) {
            try {
                Scheduler::run($call);
                self::fail("{$method}(-1) did not throw");
            } catch (\ValueError $error) {
                self::assertSame(
                    "Ocean\\Async\\Async::{$method}(): Argument #1 (\$milliseconds) must be greater than or equal to 0",
                    $error->getMessage(),
                );
            }
        }
    }

    public function testInAForkedChildACallReturnsForked(): void
    {
        if (!\function_exists('pcntl_fork')) {
            self::markTestSkipped('needs pcntl');
        }
        $process = proc_open(
            [\PHP_BINARY, __DIR__ . '/Fixture/forked.php', \dirname(__DIR__, 3) . '/vendor/autoload.php'],
            [1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
            $pipes,
        );
        self::assertIsResource($process);
        $stdout = stream_get_contents($pipes[1]);
        $stderr = stream_get_contents($pipes[2]);
        $status = proc_close($process);

        self::assertSame("child: Forked\nparent: ok\n", $stdout, $stderr === false ? '' : $stderr);
        self::assertSame(0, $status);
    }

    /**
     * Nothing is left running in the extension: what a scope cancelled was
     * cancelled there too, not just forgotten. The test builds of the
     * extension (the CI image) count the operations alive.
     */
    private static function assertNothingRuns(): void
    {
        self::assertSame([], \Ocean\Ext\wait(0), 'no operation finished uncollected');
        if (\function_exists('ocean_probe_live_operations')) {
            self::assertSame(0, ocean_probe_live_operations(), 'no operation is alive in the extension');
        }
    }

    /**
     * Runs the scheduler with $main and measures it.
     *
     * @template T
     *
     * @param \Closure(): T $main
     *
     * @return array{T, float} what $main returned, and the milliseconds it took
     */
    private static function runTimed(\Closure $main): array
    {
        $start = hrtime(true);
        $result = Scheduler::run($main);

        return [$result, (hrtime(true) - $start) / 1e6];
    }
}
