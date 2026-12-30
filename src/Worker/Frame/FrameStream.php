<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

use Ocean\Result;

/**
 * Reads and writes whole frames on a blocking stream, one at a time
 * (ADR-0015). The worker loop reads and writes through FrameChannel
 * instead, the extension's operations; this form serves workers that
 * answer one frame at a time, as the runtime's test workers do.
 */
final readonly class FrameStream
{
    /**
     * @param resource $stream an open, blocking stream
     */
    public function __construct(
        private mixed $stream,
    ) {}

    /**
     * Reads one frame and returns its payload, or null when the stream ends
     * cleanly before a new frame starts.
     *
     * @return Result<string|null, FrameError>
     */
    public function read(): Result
    {
        $prefix = $this->readUpTo(4);
        if ($prefix === '') {
            return Result::ok(null);
        }
        if (\strlen($prefix) < 4) {
            return Result::err(FrameError::StreamEnded);
        }

        $length = Codec::u32At($prefix, 0);
        if ($length > Codec::MAX_PAYLOAD) {
            return Result::err(FrameError::TooLarge);
        }
        $payload = $this->readUpTo($length);
        if (\strlen($payload) < $length) {
            return Result::err(FrameError::StreamEnded);
        }

        return Result::ok($payload);
    }

    /**
     * Writes a complete frame, as returned by Codec::encodeResponse() or
     * Codec::readyFrame().
     *
     * @return Result<null, FrameError>
     */
    public function write(string $frame): Result
    {
        $length = \strlen($frame);
        $written = 0;
        while ($written < $length) {
            // A closed or broken channel makes fwrite() fail with a notice;
            // the failure is reported as a value instead. Pipes and sockets
            // accept partial writes once their buffer is full.
            $count = @fwrite($this->stream, $written === 0 ? $frame : substr($frame, $written));
            if ($count === false || $count === 0) {
                return Result::err(FrameError::WriteFailed);
            }
            $written += $count;
        }
        if (!@fflush($this->stream)) {
            return Result::err(FrameError::WriteFailed);
        }

        return Result::ok(null);
    }

    /**
     * Up to $length bytes; fewer only when the stream ends first. A read
     * timeout is not an end: PHP gives a socket default_socket_timeout
     * (60 s by default), after which fread() fails as at the end, and an
     * idle worker waits for its next request however long it takes.
     */
    private function readUpTo(int $length): string
    {
        $data = '';
        while (\strlen($data) < $length) {
            $chunk = fread($this->stream, $length - \strlen($data));
            if ($chunk === false || $chunk === '') {
                if (stream_get_meta_data($this->stream)['timed_out']) {
                    continue;
                }
                break;
            }
            $data .= $chunk;
        }

        return $data;
    }
}
