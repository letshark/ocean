<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

use Ocean\Async\AsyncError;
use Ocean\Async\Scheduler;
use Ocean\Ext\Channel;
use Ocean\Result;

/**
 * Reads and writes whole frames on the worker's end of the channel to the
 * runtime (ADR-0015), as operations of the `ocean` extension. A read or a
 * write suspends only the calling task, so new requests and the I/O of the
 * requests in flight arrive through the scheduler's one wait (point 7).
 *
 * The extension keeps what a cancelled read received for the next read.
 * A frame whose write started is written whole even if the writing task
 * is cancelled, and two frames' bytes never interleave.
 */
final readonly class FrameChannel
{
    /** The extension's failure codes for reads and writes (stubs/ocean.php). */
    private const array FAILURES = [
        1 => FrameError::StreamEnded,
        2 => FrameError::TooLarge,
        3 => FrameError::ReadFailed,
        4 => FrameError::WriteFailed,
    ];

    private function __construct(
        private Channel $channel,
    ) {}

    /**
     * The channel on the descriptors $input and $output: 0 and 1 in a
     * worker, one Unix socket whose other end the runtime holds.
     *
     * @throws \Ocean\Ext\ExtensionException if a descriptor is not an open Unix socket
     */
    public static function open(int $input, int $output): self
    {
        return new self(\Ocean\Ext\channel($input, $output));
    }

    /**
     * Reads one frame and returns its payload, or null when the runtime
     * closed the channel between frames.
     *
     * @return Result<string|null, FrameError|AsyncError>
     */
    public function read(): Result
    {
        return Scheduler::current()
            ->await(fn (): int => \Ocean\Ext\read_frame($this->channel))
            ->andThen(self::outcome(...));
    }

    /**
     * Writes a complete frame, as Codec encodes it.
     *
     * @return Result<null, FrameError|AsyncError>
     */
    public function write(string $frame): Result
    {
        return Scheduler::current()
            ->await(fn (): int => \Ocean\Ext\write_frame($this->channel, $frame))
            ->andThen(self::outcome(...));
    }

    /**
     * An operation's result: a payload, null, or a failure code.
     *
     * @return Result<string|null, FrameError>
     */
    private static function outcome(mixed $result): Result
    {
        if (\is_int($result)) {
            return Result::err(self::FAILURES[$result] ?? throw new \LogicException(
                "the extension's channel failed with code {$result}, which Ocean does not know",
            ));
        }
        \assert($result === null || \is_string($result));

        return Result::ok($result);
    }
}
