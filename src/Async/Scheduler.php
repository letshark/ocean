<?php

declare(strict_types=1);

namespace Ocean\Async;

use Ocean\Ext\ExtensionException;
use Ocean\Result;

/**
 * The worker's one event loop (ADR-0004). A task is a Fiber: a call that
 * waits starts an operation in the `ocean` extension, which returns a
 * ticket, and suspends the task. Once no task can run, the loop collects
 * every finished operation in one Ocean\Ext\wait() and resumes the tasks
 * whose results arrived.
 *
 * The ticket table of the extension is one per process, so there is one
 * scheduler per worker, running for as long as the worker does. It is the
 * one piece of static state in Ocean's PHP: the slot of the running
 * scheduler, which Async's calls need and which is empty outside run().
 *
 * @internal Applications use Ocean\Async\Async; the worker loop and the
 *           drivers use this class.
 */
final class Scheduler
{
    /**
     * The longest wait in Rust: PHP runs signal handlers only between VM
     * instructions (ADR-0004 point 4). The extension enforces it too.
     */
    public const int MAX_WAIT_MS = 100;

    /** ExtensionException's code in a forked child. */
    private const int FORKED = 1;

    private static ?self $current = null;

    /** @var \SplQueue<array{Task, mixed}> tasks ready to run, with the value to resume them with */
    private readonly \SplQueue $ready;

    /** @var array<int, Scope> the scope of each operation a task waits for, by ticket */
    private array $waiting = [];

    /** @var \WeakMap<\Fiber, Task> */
    private readonly \WeakMap $tasks;

    /** @var array<int, Scope> open scopes with a deadline, by object id */
    private array $deadlines = [];

    private readonly Scope $root;

    private int $waits = 0;

    private function __construct()
    {
        $this->ready = new \SplQueue();
        $this->tasks = new \WeakMap();
        $this->root = new Scope($this, null, null);
    }

    /**
     * Runs $main as the first task, and every task started meanwhile,
     * until none is left. Returns what $main returned, or throws what it
     * threw once the other tasks have ended.
     *
     * @template T
     *
     * @param \Closure(): T $main
     *
     * @return T
     *
     * @throws \LogicException if a scheduler is running already
     */
    public static function run(\Closure $main): mixed
    {
        if (self::$current !== null) {
            throw new \LogicException('the scheduler is running already: a worker has one event loop');
        }
        $scheduler = new self();
        self::$current = $scheduler;
        try {
            $task = $scheduler->start($main, $scheduler->root, null);
            $scheduler->loop();
        } finally {
            self::$current = null;
        }
        if (!$task->isDone()) {
            throw new \LogicException('the scheduler has nothing left to run, and its first task has not ended');
        }
        $failure = $task->failure();
        if ($failure !== null) {
            throw $failure;
        }

        return $task->value();
    }

    /**
     * The running scheduler.
     *
     * @throws \LogicException outside run()
     */
    public static function current(): self
    {
        return self::$current ?? throw new \LogicException(
            'Ocean\Async runs inside the scheduler: in a request, or in Ocean\Async\Scheduler::run()',
        );
    }

    /**
     * Starts $body as a task with a scope of its own inside the root
     * scope: cancelling it, or its failure, touches no other task. The
     * worker loop starts each request this way.
     *
     * @param \Closure(): mixed $body
     */
    public function spawn(\Closure $body): Task
    {
        $scope = $this->root->child(null);

        return $this->start($body, $scope, static function () use ($scope): void {
            $scope->close();
        });
    }

    /**
     * Starts an operation with $start, which returns its ticket, and
     * suspends the calling task until it finishes. Returns its result, or
     * the AsyncError that ended the task's scope; in an ended scope,
     * nothing is started.
     *
     * If the task is destroyed meanwhile (the scheduler failed), the
     * operation is cancelled rather than left running.
     *
     * @param \Closure(): int $start
     *
     * @return Result<mixed, AsyncError>
     */
    public function await(\Closure $start): Result
    {
        $task = $this->currentTask();
        $scope = $task->scope;
        $ended = $scope->ended();
        if ($ended !== null) {
            return Result::err($ended);
        }
        try {
            $ticket = $start();
        } catch (ExtensionException $error) {
            if ($error->getCode() === self::FORKED) {
                return Result::err(AsyncError::Forked);
            }
            throw $error;
        }
        $this->waiting[$ticket] = $scope;
        $scope->watch($ticket, $task);

        $resumed = false;
        try {
            $outcome = $task->suspend();
            $resumed = true;
        } finally {
            if (!$resumed && $scope->release($ticket) !== null) {
                unset($this->waiting[$ticket]);
                \Ocean\Ext\cancel($ticket);
            }
        }
        \assert($outcome instanceof Result);

        return $outcome;
    }

    /**
     * Async::all(): runs each closure as a task in a scope inside the
     * caller's, and suspends the caller until all of them have ended.
     *
     * @param list<\Closure(): Result<mixed, \UnitEnum>> $bodies
     *
     * @return Result<list<mixed>, \UnitEnum>
     */
    public function all(array $bodies): Result
    {
        $task = $this->currentTask();
        $ended = $task->scope->ended();
        if ($ended !== null) {
            return Result::err($ended);
        }
        if ($bodies === []) {
            return Result::ok([]);
        }
        $scope = $task->scope->child(null);
        $join = new Join($this, $task, $scope, \count($bodies));
        foreach ($bodies as $position => $body) {
            $this->start($body, $scope, static function (Task $done) use ($join, $position): void {
                $join->done($position, $done);
            });
        }

        $outcome = $task->suspend();
        if ($outcome instanceof \Throwable) {
            throw $outcome;
        }
        \assert($outcome instanceof Result);

        return $outcome;
    }

    /**
     * Async::timeout(): runs $body in the calling task, with a scope that
     * times out after $milliseconds.
     *
     * @param \Closure(): Result<mixed, \UnitEnum> $body
     *
     * @return Result<mixed, \UnitEnum>
     */
    public function timeout(int $milliseconds, \Closure $body): Result
    {
        $task = $this->currentTask();
        $parent = $task->scope;
        $ended = $parent->ended();
        if ($ended !== null) {
            return Result::err($ended);
        }
        $scope = $parent->child(hrtime(true) + $milliseconds * 1_000_000);
        $task->scope = $scope;
        try {
            $returned = $body();
        } finally {
            $task->scope = $parent;
            $ended = $scope->ended();
            $scope->close();
        }
        if (!$returned instanceof Result) {
            throw new \LogicException(\sprintf(
                'Async::timeout(): the closure returned %s, not an %s',
                get_debug_type($returned),
                Result::class,
            ));
        }
        if ($ended !== null && $returned->isOk()) {
            return Result::err($ended);
        }

        return $returned;
    }

    /** How many times the loop has waited in Rust; one wait may resume many tasks. */
    public function waits(): int
    {
        return $this->waits;
    }

    /** Queues $task to be resumed with $value. */
    public function resume(Task $task, mixed $value): void
    {
        $this->ready->enqueue([$task, $value]);
    }

    /** The operation of $ticket no longer resumes anything. */
    public function forgetTicket(int $ticket): void
    {
        unset($this->waiting[$ticket]);
    }

    /** The loop times $scope out at its deadline. */
    public function watchDeadline(Scope $scope): void
    {
        $this->deadlines[spl_object_id($scope)] = $scope;
    }

    public function forgetDeadline(Scope $scope): void
    {
        unset($this->deadlines[spl_object_id($scope)]);
    }

    /**
     * @param \Closure(): mixed         $body
     * @param \Closure(Task): void|null $onDone
     */
    private function start(\Closure $body, Scope $scope, ?\Closure $onDone): Task
    {
        $task = new Task($body, $scope, $onDone);
        $this->tasks[$task->fiber()] = $task;
        $this->resume($task, null);

        return $task;
    }

    private function loop(): void
    {
        while (true) {
            while (!$this->ready->isEmpty()) {
                [$task, $value] = $this->ready->dequeue();
                $task->step($value);
            }
            $timeout = $this->timeOutScopes();
            if (!$this->ready->isEmpty()) {
                continue;
            }
            if ($this->waiting === []) {
                return;
            }
            $this->waits++;
            foreach (\Ocean\Ext\wait($timeout) as $ticket => $result) {
                $scope = $this->waiting[$ticket] ?? null;
                unset($this->waiting[$ticket]);
                $task = $scope?->release($ticket);
                if ($task !== null) {
                    $this->resume($task, Result::ok($result));
                }
            }
        }
    }

    /**
     * Times out the scopes whose deadline has passed, and returns how long
     * the next wait may last: until the nearest deadline, at most
     * MAX_WAIT_MS.
     */
    private function timeOutScopes(): int
    {
        $now = hrtime(true);
        $timeout = self::MAX_WAIT_MS;
        foreach ($this->deadlines as $scope) {
            \assert($scope->deadline !== null);
            if ($scope->deadline <= $now) {
                $scope->cancel(AsyncError::TimedOut);
            } else {
                $timeout = min($timeout, intdiv($scope->deadline - $now + 999_999, 1_000_000));
            }
        }

        return $timeout;
    }

    /** @throws \LogicException outside a task of this scheduler */
    private function currentTask(): Task
    {
        $fiber = \Fiber::getCurrent();
        $task = $fiber === null ? null : ($this->tasks[$fiber] ?? null);

        return $task ?? throw new \LogicException(
            'Ocean\Async runs inside a task of the scheduler, not in a Fiber of its own',
        );
    }
}
