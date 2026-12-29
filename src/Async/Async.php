<?php

declare(strict_types=1);

namespace Ocean\Async;

use Ocean\Result;

/**
 * Concurrency for application code. Every call runs inside the worker's
 * scheduler (a request, or Scheduler::run()), suspends only the calling
 * task, and returns a Result.
 *
 * A task finds out that its scope ended (cancelled, timed out) from the
 * Result of its next call: every call in an ended scope returns that
 * AsyncError at once, without waiting, so the task runs on to its end.
 *
 * Time passes for a deadline only while tasks wait: a stretch of PHP that
 * never waits is not interrupted.
 */
final class Async
{
    private function __construct() {}

    /**
     * Suspends the calling task for $milliseconds; other tasks run
     * meanwhile.
     *
     * @return Result<null, AsyncError>
     */
    #[\NoDiscard]
    public static function sleep(int $milliseconds): Result
    {
        self::requireNonNegative('sleep', $milliseconds);

        return Scheduler::current()->await(static fn (): int => \Ocean\Ext\timer($milliseconds));
    }

    /**
     * Runs each closure as a task of its own, concurrently, and returns
     * their values in the order of the closures. Each closure returns a
     * Result: the first Err, in the order the tasks end, cancels the
     * others and is returned once they have ended. A closure that throws
     * cancels the others too, and the exception is rethrown here.
     *
     * The tasks belong to a scope inside the caller's: cancelling the
     * caller's scope cancels them, and their failure cancels only each
     * other.
     *
     * @template T
     * @template E of \UnitEnum
     *
     * @param \Closure(): Result<T, E> ...$tasks
     *
     * @return Result<list<T>, E|AsyncError>
     */
    #[\NoDiscard]
    public static function all(\Closure ...$tasks): Result
    {
        return Scheduler::current()->all(array_values($tasks));
    }

    /**
     * Runs $task in a scope that ends after $milliseconds: what it waits
     * for then is cancelled, and its calls return AsyncError::TimedOut.
     * Returns the Result of $task, or Err(TimedOut) if it returned a value
     * after the deadline.
     *
     * @template T
     * @template E of \UnitEnum
     *
     * @param \Closure(): Result<T, E> $task
     *
     * @return Result<T, E|AsyncError>
     */
    #[\NoDiscard]
    public static function timeout(int $milliseconds, \Closure $task): Result
    {
        self::requireNonNegative('timeout', $milliseconds);

        return Scheduler::current()->timeout($milliseconds, $task);
    }

    private static function requireNonNegative(string $method, int $milliseconds): void
    {
        if ($milliseconds < 0) {
            throw new \ValueError(self::class . "::{$method}(): Argument #1 (\$milliseconds) must be greater than or equal to 0");
        }
    }
}
