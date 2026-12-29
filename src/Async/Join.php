<?php

declare(strict_types=1);

namespace Ocean\Async;

use Ocean\Result;

/**
 * The tasks of one Async::all() call, and the task waiting for them. The
 * first failure, an Err or an exception, cancels the others' scope; once
 * every task has ended, the waiting task is resumed with the outcome.
 *
 * @internal
 */
final class Join
{
    private int $remaining;

    /** @var array<int, mixed> the values of the tasks that succeeded, by position */
    private array $values = [];

    /** @var Result<never, \UnitEnum>|\Throwable|null */
    private Result|\Throwable|null $failure = null;

    public function __construct(
        private readonly Scheduler $scheduler,
        private readonly Task $waiting,
        private readonly Scope $scope,
        int $count,
    ) {
        $this->remaining = $count;
    }

    /** Records the end of the task at $position. */
    public function done(int $position, Task $task): void
    {
        $this->remaining--;
        if ($this->failure === null) {
            $failure = $task->failure() ?? $this->failureOf($position, $task->value());
            if ($failure !== null) {
                $this->failure = $failure;
                $this->scope->cancel(AsyncError::Cancelled);
            }
        }
        if ($this->remaining === 0) {
            $outcome = $this->outcome();
            $this->scope->close();
            $this->scheduler->resume($this->waiting, $outcome);
        }
    }

    /**
     * Keeps the value of a task that succeeded, or returns why it failed.
     *
     * @return Result<never, \UnitEnum>|\Throwable|null
     */
    private function failureOf(int $position, mixed $returned): Result|\Throwable|null
    {
        if (!$returned instanceof Result) {
            return new \LogicException(\sprintf(
                'Async::all(): the closure at position %d returned %s, not an %s',
                $position,
                get_debug_type($returned),
                Result::class,
            ));
        }
        if ($returned->isErr()) {
            return $returned;
        }
        $this->values[$position] = $returned->unwrapOr(null);

        return null;
    }

    /** @return Result<list<mixed>, \UnitEnum>|\Throwable */
    private function outcome(): Result|\Throwable
    {
        if ($this->failure !== null) {
            return $this->failure;
        }
        // Every task succeeded, but the caller's scope ended meanwhile.
        $ended = $this->scope->ended();
        if ($ended !== null) {
            return Result::err($ended);
        }
        ksort($this->values);

        return Result::ok(array_values($this->values));
    }
}
