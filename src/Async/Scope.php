<?php

declare(strict_types=1);

namespace Ocean\Async;

use Ocean\Result;

/**
 * Owns the operations its tasks wait for, and the scopes inside it
 * (spike S3, decision 3). Ending a scope early, cancelled or timed out,
 * cancels every operation it waits for, resumes the waiting tasks with
 * that AsyncError, and ends the scopes inside it the same way; from then
 * on, every call in it returns that error at once.
 *
 * @internal
 */
final class Scope
{
    /** Why it ended early; null while it is open or once it closed normally. */
    private ?AsyncError $ended = null;

    /** @var array<int, Task> the tasks waiting for an operation, by ticket */
    private array $tickets = [];

    /** @var array<int, self> open scopes inside this one, by object id */
    private array $children = [];

    /**
     * @param int|null $deadline hrtime(true) at which it times out, or null
     */
    public function __construct(
        private readonly Scheduler $scheduler,
        private readonly ?self $parent,
        public readonly ?int $deadline,
    ) {}

    /**
     * A scope inside this one, ended already if this one is.
     *
     * @param int|null $deadline hrtime(true) at which it times out, or null
     */
    public function child(?int $deadline): self
    {
        $child = new self($this->scheduler, $this, $deadline);
        $child->ended = $this->ended;
        $this->children[spl_object_id($child)] = $child;
        if ($deadline !== null && $child->ended === null) {
            $this->scheduler->watchDeadline($child);
        }

        return $child;
    }

    /** Why the scope ended early, or null. */
    public function ended(): ?AsyncError
    {
        return $this->ended;
    }

    /** Records that $task waits for the operation of $ticket. */
    public function watch(int $ticket, Task $task): void
    {
        $this->tickets[$ticket] = $task;
    }

    /** The task that waited for $ticket, which no longer does. */
    public function release(int $ticket): ?Task
    {
        $task = $this->tickets[$ticket] ?? null;
        unset($this->tickets[$ticket]);

        return $task;
    }

    /**
     * Ends the scope early with $reason, and every scope inside it. A
     * scope that has ended already keeps its first reason.
     */
    public function cancel(AsyncError $reason): void
    {
        if ($this->ended !== null) {
            return;
        }
        $this->ended = $reason;
        $this->scheduler->forgetDeadline($this);
        $tickets = $this->tickets;
        $this->tickets = [];
        foreach ($tickets as $ticket => $task) {
            $this->scheduler->forgetTicket($ticket);
            \Ocean\Ext\cancel($ticket);
            $this->scheduler->resume($task, Result::err($reason));
        }
        foreach ($this->children as $child) {
            $child->cancel($reason);
        }
    }

    /**
     * Ends the scope when its owner is done with it: anything it still
     * waits for is cancelled, and it leaves its parent.
     */
    public function close(): void
    {
        if ($this->tickets !== [] || $this->children !== []) {
            $this->cancel(AsyncError::Cancelled);
        }
        $this->scheduler->forgetDeadline($this);
        if ($this->parent !== null) {
            unset($this->parent->children[spl_object_id($this)]);
        }
    }
}
