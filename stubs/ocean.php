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
 * - 3: a result could not be converted to a PHP value;
 * - 4: a channel's descriptor is not open, is no Unix socket, or cannot
 *   be read and written asynchronously.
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

/**
 * The worker's channel to the runtime: an opaque handle, bound to the
 * process that opened it. Only channel() creates one.
 */
final class Channel
{
    /** @throws \Exception always: only channel() creates a Channel */
    public function __construct() {}
}

/**
 * Opens the channel on the descriptors $input and $output, Unix sockets
 * that may be the same; a worker's are 0 and 1, one socket. The extension
 * reads and writes duplicates of them. Both become non-blocking, as the
 * descriptors they duplicate do: PHP must not read or write them itself
 * afterwards.
 *
 * @param non-negative-int $input
 * @param non-negative-int $output
 *
 * @throws ExtensionException
 */
function channel(int $input, int $output): Channel {}

/**
 * Starts reading the next frame and returns its ticket. Its result in
 * wait() is the frame's payload, a string (empty for a frame of 0 bytes);
 * null when the peer closed the channel between frames; or a failure
 * code:
 *
 * - 1: the channel ended inside a frame;
 * - 2: a frame announced a payload of more than 16 MiB;
 * - 3: reading failed.
 *
 * A cancelled read loses nothing: the next one starts where it stopped.
 * After a failure, every later read fails with the same code.
 *
 * @return positive-int
 *
 * @throws ExtensionException
 */
function read_frame(Channel $channel): int {}

/**
 * Starts writing $frame, a whole frame (a big-endian u32 payload length,
 * then the payload, at most 16 MiB), and returns its ticket. Its result in
 * wait() is null once the frame is written, or the failure code 4:
 * writing failed, the peer gone. After a failure, every later write fails
 * too.
 *
 * A frame, once started, is written whole, even if its operation is
 * cancelled; no two frames' bytes interleave.
 *
 * @return positive-int
 *
 * @throws ExtensionException
 */
function write_frame(Channel $channel, string $frame): int {}
