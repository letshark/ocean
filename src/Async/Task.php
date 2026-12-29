<?php

declare(strict_types=1);

namespace Ocean\Async;

/**
 * One task of the scheduler: a Fiber, and the scope its calls belong to.
 * It suspends only through the scheduler (Scheduler::await(), all()),
 * which knows what will resume it.
 *
 * A task that throws fails alone: the exception is kept here and handed
 * to whoever waits for the task (Async::all(), Scheduler::run()); the
 * scheduler and the other tasks go on.
 *
 * @internal
 */
final class Task
{
    /** The scope its calls belong to now; Async::timeout() narrows it for a while. */
    public Scope $scope;

    private readonly \Fiber $fiber;

    /** Whether the Fiber's last suspension came from the scheduler. */
    private bool $suspended = false;

    private bool $done = false;

    private mixed $value = null;

    private ?\Throwable $failure = null;

    /**
     * @param \Closure(): mixed        $body
     * @param \Closure(self): void|null $onDone called once, when the task ends
     */
    public function __construct(
        \Closure $body,
        Scope $scope,
        private readonly ?\Closure $onDone,
    ) {
        $this->scope = $scope;
        $this->fiber = new \Fiber($body);
    }

    public function fiber(): \Fiber
    {
        return $this->fiber;
    }

    /**
     * Runs the task, resumed with $value, until it suspends or ends.
     * Called by the scheduler's loop only.
     *
     * @throws \LogicException if the Fiber was suspended by something else
     *                         than the scheduler, which could never resume it
     */
    public function step(mixed $value): void
    {
        $this->suspended = false;
        try {
            if ($this->fiber->isStarted()) {
                $this->fiber->resume($value);
            } else {
                $this->fiber->start();
            }
        } catch (\Throwable $failure) {
            $this->end(null, $failure);

            return;
        }
        if ($this->fiber->isTerminated()) {
            $this->end($this->fiber->getReturn(), null);

            return;
        }
        if (!$this->suspended) {
            throw new \LogicException(
                'a task suspended its Fiber outside the scheduler, which cannot resume it:'
                . ' wait with Ocean\Async\Async, not Fiber::suspend()',
            );
        }
    }

    /**
     * Suspends the task until the scheduler resumes it, and returns the
     * value it is resumed with. Called from inside the task only.
     */
    public function suspend(): mixed
    {
        $this->suspended = true;

        return \Fiber::suspend();
    }

    public function isDone(): bool
    {
        return $this->done;
    }

    /** What the task returned; null while it runs or if it threw. */
    public function value(): mixed
    {
        return $this->value;
    }

    /** What the task threw; null while it runs or if it returned. */
    public function failure(): ?\Throwable
    {
        return $this->failure;
    }

    /**
     * Cancels the task's scope: what it waits for is cancelled, and its
     * calls return AsyncError::Cancelled. For a task with a scope of its
     * own (Scheduler::spawn()).
     */
    public function cancel(): void
    {
        $this->scope->cancel(AsyncError::Cancelled);
    }

    private function end(mixed $value, ?\Throwable $failure): void
    {
        $this->done = true;
        $this->value = $value;
        $this->failure = $failure;
        if ($this->onDone !== null) {
            ($this->onDone)($this);
        }
    }
}
