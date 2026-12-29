<?php

declare(strict_types=1);

namespace Ocean\Async;

/**
 * Why an asynchronous operation did not produce its value. Errors are
 * values: the scheduler's calls return them in a Result instead of
 * throwing (spike S3, decision 5).
 */
enum AsyncError
{
    /**
     * The task's scope was cancelled: a sibling in Async::all() failed,
     * or the scope's owner (the request, in a worker) cancelled it.
     */
    case Cancelled;
    /** The task's scope reached the deadline of an Async::timeout(). */
    case TimedOut;
    /**
     * This process was forked from the one that started the I/O runtime,
     * which belongs to the parent (ADR-0021).
     */
    case Forked;
}
