<?php

declare(strict_types=1);

namespace Ocean\Tests\Worker\Frame;

use Ocean\Result;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(FrameStream::class)]
final class FrameStreamTest extends TestCase
{
    public function testReadsFramesBackToBackThenACleanEnd(): void
    {
        $stream = new FrameStream(self::streamWith("\x00\x00\x00\x02hi\x00\x00\x00\x00"));

        self::assertSame('hi', self::valueOf($stream->read()));
        self::assertSame('', self::valueOf($stream->read()));
        self::assertNull(self::valueOf($stream->read()));
        self::assertNull(self::valueOf($stream->read()));
    }

    public function testAnEmptyStreamEndsCleanly(): void
    {
        self::assertNull(self::valueOf((new FrameStream(self::streamWith('')))->read()));
    }

    public function testAReadTimeoutIsNotTheEndOfTheStream(): void
    {
        // A socket whose writer, another PHP process, is silent for longer
        // than the reader's timeout before each half of a frame.
        $process = proc_open(
            [\PHP_BINARY, '-r', 'usleep(300000); fwrite(STDOUT, "\x00\x00\x00\x02"); usleep(300000); fwrite(STDOUT, "hi");'],
            [1 => ['socket']],
            $pipes,
        );
        self::assertIsResource($process);
        stream_set_timeout($pipes[1], 0, 50000);

        try {
            $stream = new FrameStream($pipes[1]);
            self::assertSame('hi', self::valueOf($stream->read()));
            self::assertNull(self::valueOf($stream->read()));
        } finally {
            fclose($pipes[1]);
            proc_close($process);
        }
    }

    public function testRefusesAStreamThatEndsInsideAFrame(): void
    {
        foreach (["\x00\x00", "\x00\x00\x00\x03a"] as $bytes) {
            self::assertSame(
                FrameError::StreamEnded,
                self::errorOf((new FrameStream(self::streamWith($bytes)))->read()),
                bin2hex($bytes),
            );
        }
    }

    public function testRefusesALengthOverTheLimitBeforeReadingIt(): void
    {
        $over = pack('N', Codec::MAX_PAYLOAD + 1);

        self::assertSame(FrameError::TooLarge, self::errorOf((new FrameStream(self::streamWith($over)))->read()));
    }

    public function testWritesFramesThatReadBackUnchanged(): void
    {
        $resource = self::streamWith('');
        $stream = new FrameStream($resource);
        $large = str_repeat("\x00\xab", 512 * 1024);

        self::valueOf($stream->write(Codec::readyFrame('b1', 'e1')));
        self::valueOf($stream->write(pack('N', \strlen($large)) . $large));
        rewind($resource);

        self::assertSame("\x03\x00\x03\x00\x00\x00\x02b1\x00\x00\x00\x02e1", self::valueOf($stream->read()));
        self::assertSame($large, self::valueOf($stream->read()));
        self::assertNull(self::valueOf($stream->read()));
    }

    public function testAFailedWriteIsAValueNotANotice(): void
    {
        $path = tempnam(sys_get_temp_dir(), 'ocean-frame-');
        self::assertIsString($path);
        $readOnly = fopen($path, 'r');
        self::assertIsResource($readOnly);

        try {
            self::assertSame(FrameError::WriteFailed, self::errorOf((new FrameStream($readOnly))->write(Codec::readyFrame('b1', 'e1'))));
        } finally {
            fclose($readOnly);
            unlink($path);
        }
    }

    /**
     * @return resource
     */
    private static function streamWith(string $bytes): mixed
    {
        $stream = fopen('php://memory', 'w+b');
        self::assertIsResource($stream);
        fwrite($stream, $bytes);
        rewind($stream);

        return $stream;
    }

    /**
     * @template T
     *
     * @param Result<T, FrameError> $result
     *
     * @return T
     */
    private static function valueOf(Result $result): mixed
    {
        return $result->match(
            ok: static fn (mixed $value): mixed => $value,
            err: static fn (FrameError $error): never => self::fail("expected a value, got {$error->name}"),
        );
    }

    /**
     * @param Result<mixed, FrameError> $result
     */
    private static function errorOf(Result $result): FrameError
    {
        return $result->match(
            ok: static fn (mixed $value): never => self::fail('expected an error, got a value'),
            err: static fn (FrameError $error): FrameError => $error,
        );
    }
}
