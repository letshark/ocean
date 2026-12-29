<?php

// The declarations of the `ocean` extension (ADR-0021), for the analyzer.
// sea reads this copy, built into it, for every application; the package
// ships it too, for other tools, and Composer does not autoload it. The
// extension registers the same functions and classes:
// crates/ocean-ext/phpt/ext/002-stubs.phpt compares the two, so neither
// changes alone. Types beyond PHP's own (generics, shapes) are written
// in the docblocks.
//
// Internal: applications use the framework's classes, which wrap these,
// and these may change in any release.

declare(strict_types=1);

namespace Ocean\Ext;

/**
 * The extension's version: the version of Ocean it was built with, which
 * must be the letshark/ocean package's.
 *
 * @return non-empty-string
 */
function version(): string {}

/**
 * Thrown by the extension's functions at the call, before anything
 * starts. A failed operation is not thrown: wait() delivers it as its
 * result. The code says why:
 *
 * - 1: this process was forked after the extension's runtime started,
 *   and the runtime belongs to the parent;
 * - 2: the runtime could not start;
 * - 3: a result could not be converted to a PHP value.
 *
 * An argument out of range is a ValueError instead.
 */
final class ExtensionException extends \Exception {}

/**
 * Starts a timer and returns its ticket. When the timer fires, wait()
 * reports the ticket with the result null.
 *
 * @param non-negative-int $milliseconds
 *
 * @return positive-int
 *
 * @throws ExtensionException
 */
function timer(int $milliseconds): int {}

/**
 * Returns every operation that finished since the last call, as
 * [ticket => result] in order of completion. Waits up to $milliseconds,
 * and never more than 100, for the first one; returns an empty array at
 * once if nothing is running. Operations progress only inside this
 * function and cancel().
 *
 * @param non-negative-int $milliseconds
 *
 * @return array<positive-int, mixed>
 *
 * @throws ExtensionException
 */
function wait(int $milliseconds): array {}

/**
 * Cancels the operation of $ticket and returns whether there was one: a
 * running operation is dropped before this returns, and a finished one
 * is discarded without being reported.
 *
 * @throws ExtensionException
 */
function cancel(int $ticket): bool {}
